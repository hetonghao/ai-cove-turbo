use std::{
    fs, io,
    path::{Path, PathBuf},
};

// Only replace the exact LaunchAgent shape written by Turbo's autostart plugin.
#[derive(serde::Deserialize)]
#[serde(rename_all = "PascalCase", deny_unknown_fields)]
struct LaunchAgent {
    label: String,
    program_arguments: (PathBuf, String),
    run_at_load: bool,
}

pub(super) fn should_register(
    home: &Path,
    name: &str,
    executable: &Path,
    initialized: bool,
) -> bool {
    // Never make a Cargo build the login copy, even if it is the first copy run.
    if is_build(executable) {
        return false;
    }
    let file = home
        .join("Library/LaunchAgents")
        .join(format!("{name}.plist"));
    match fs::symlink_metadata(&file) {
        Err(error) => return !initialized && error.kind() == io::ErrorKind::NotFound,
        Ok(meta) if !meta.is_file() => return false,
        Ok(_) => {}
    }
    // Only the installed app can repair an existing registration.
    if !executable.starts_with("/Applications") {
        return false;
    }
    let Ok(agent) = plist::from_file::<_, LaunchAgent>(file) else {
        return false;
    };
    let (previous, argument) = agent.program_arguments;
    agent.label == name
        && agent.run_at_load
        && argument == "--background"
        && previous.is_absolute()
        && previous.file_name() == executable.file_name()
        && previous != executable
        && (is_build(&previous) || matches!(previous.try_exists(), Ok(false)))
}

fn is_build(executable: &Path) -> bool {
    executable
        .ancestors()
        .any(|dir| dir.ends_with("target/debug") || dir.ends_with("target/release"))
}

#[cfg(test)]
mod tests {
    use super::should_register;
    use std::{fs, io, os::unix::fs::symlink, path::Path};

    const NAME: &str = "AI Cove Turbo";
    const INSTALLED: &str = "/Applications/AI Cove Turbo.app/Contents/MacOS/ai-cove-turbo";
    const BUILD: &str =
        "work/target/release/acceptance-b/AI Cove Turbo.app/Contents/MacOS/ai-cove-turbo";

    fn agent(executable: &str) -> String {
        format!(
            r#"<plist version="1.0"><dict>
            <key>Label</key><string>{NAME}</string>
            <key>ProgramArguments</key><array><string>{executable}</string><string>--background</string></array>
            <key>RunAtLoad</key><true/>
            </dict></plist>"#
        )
    }

    #[test]
    fn installed_app_repairs_a_build_registration_only_once() -> io::Result<()> {
        let home = tempfile::tempdir()?;
        let dir = home.path().join("Library/LaunchAgents");
        fs::create_dir_all(&dir)?;
        let file = dir.join("AI Cove Turbo.plist");
        let build = home.path().join(BUILD);
        fs::create_dir_all(
            build
                .parent()
                .ok_or_else(|| io::Error::other("no parent"))?,
        )?;
        fs::write(&build, "")?;
        let needs_update = |exe| should_register(home.path(), NAME, exe, true);
        fs::write(&file, agent(&build.to_string_lossy()))?;
        assert!(needs_update(Path::new(INSTALLED)));
        fs::write(&file, agent(INSTALLED))?;
        assert!(!needs_update(Path::new(INSTALLED)));
        assert!(!needs_update(&build));
        Ok(())
    }

    #[test]
    fn first_install_enables_background_start_but_builds_and_opt_out_do_not() -> io::Result<()> {
        let home = tempfile::tempdir()?;
        let register = |exe: &str, initialized| {
            should_register(home.path(), NAME, Path::new(exe), initialized)
        };
        assert!(!register(&home.path().join(BUILD).to_string_lossy(), false));
        assert!(!register("/work/target/debug/ai-cove-turbo", false));
        assert!(register(INSTALLED, false));
        assert!(!register(INSTALLED, true));
        assert!(register(
            "/opt/AI Cove Turbo.app/Contents/MacOS/ai-cove-turbo",
            false
        ));
        Ok(())
    }

    #[test]
    fn custom_invalid_and_linked_agents_are_left_alone() -> io::Result<()> {
        let home = tempfile::tempdir()?;
        let dir = home.path().join("Library/LaunchAgents");
        fs::create_dir_all(&dir)?;
        let file = dir.join("AI Cove Turbo.plist");
        let register = || should_register(home.path(), NAME, Path::new(INSTALLED), false);
        let alternate = home.path().join("bin/ai-cove-turbo");
        fs::create_dir_all(home.path().join("bin"))?;
        fs::write(&alternate, "")?;
        let original = agent(&home.path().join(BUILD).to_string_lossy());
        for custom in [
            agent("/usr/bin/true"),
            agent(&alternate.to_string_lossy()),
            original.replace("<true/>", "<false/>"),
            original.replace("</array>", "<string>--custom</string></array>"),
            original.replace("--background", "--custom"),
            original.replace("</dict>", "<key>KeepAlive</key><true/></dict>"),
            String::from("invalid"),
        ] {
            fs::write(&file, custom)?;
            assert!(!register());
        }
        fs::remove_file(&alternate)?;
        fs::write(&file, agent(&alternate.to_string_lossy()))?;
        assert!(register());
        let other = home.path().join("other.plist");
        fs::rename(&file, &other)?;
        symlink(&other, &file)?;
        assert!(!register());
        Ok(())
    }
}
