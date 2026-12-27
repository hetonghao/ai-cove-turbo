//! CC Switch v4.0.63, commands/tool_discovery.rs. MIT © 2025 Jason Young.
//! Read installation paths without launching a shell or a client.
#[cfg(windows)]
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

#[cfg(windows)]
pub(crate) fn extend_windows_cli_manager_search_paths(paths: &mut BTreeSet<PathBuf>) {
    use winreg::RegKey;
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};

    let user_env = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey("Environment")
        .ok();
    let machine_env = RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey("SYSTEM\\CurrentControlSet\\Control\\Session Manager\\Environment")
        .ok();

    let registry = |name: &str| {
        user_env
            .as_ref()
            .and_then(|key| key.get_value::<String, _>(name).ok())
            .or_else(|| {
                machine_env
                    .as_ref()
                    .and_then(|key| key.get_value::<String, _>(name).ok())
            })
    };
    let process = |name: &str| std::env::var(name).ok().filter(|v| !v.trim().is_empty());
    let expand =
        |raw: &str| expand_env_chars_with_lookup(raw, &process, &registry, &mut Vec::new());
    let dir = |name: &str| {
        process(name)
            .or_else(|| registry(name))
            .map(|v| PathBuf::from(expand(&v)))
            .filter(|p| p.is_absolute())
    };
    // Installer-launched apps can inherit only the old PATH. Check both scopes.
    for key in [user_env.as_ref(), machine_env.as_ref()]
        .into_iter()
        .flatten()
    {
        if let Ok(raw) = key.get_value::<String, _>("Path") {
            paths
                .extend(std::env::split_paths(&expand(&raw)).filter(|path| {
                    path.is_absolute() && !is_windows_app_execution_alias_dir(path)
                }));
        }
    }
    for (key, subdirs) in [
        ("PNPM_HOME", &["", "bin"][..]),
        ("VOLTA_HOME", &["bin"]),
        ("NVM_SYMLINK", &[""]),
        ("SCOOP", &["shims"]),
        ("SCOOP_GLOBAL", &["shims"]),
        ("NVM_HOME", &["", ".nodejs", ".shim"]),
        ("FNM_DIR", &["aliases/default"]),
        ("APPDATA", &["npm", "nvm", "fnm/aliases/default"]),
        (
            "LOCALAPPDATA",
            &[
                "Author Software/nvm/.nodejs",
                "Author Software/nvm/.shim",
                "pnpm/bin",
                "pnpm",
                "Volta/bin",
                "Yarn/bin",
            ],
        ),
        ("ProgramData", &["scoop/shims"]),
    ] {
        if let Some(root) = dir(key) {
            paths.extend(subdirs.iter().map(|sub| root.join(sub)));
        }
    }

    paths.retain(|path| !is_windows_app_execution_alias_dir(path));
}

#[cfg(windows)]
fn is_windows_app_execution_alias_dir(path: &Path) -> bool {
    let normalized = path
        .to_string_lossy()
        .replace('/', "\\")
        .to_ascii_lowercase();
    normalized
        .trim_end_matches('\\')
        .ends_with("\\microsoft\\windowsapps")
}

fn expand_env_chars_with_lookup(
    raw: &str,
    process: &impl Fn(&str) -> Option<String>,
    registry: &impl Fn(&str) -> Option<String>,
    expanding: &mut Vec<String>,
) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(open) = rest.find('%') {
        let (prefix, after) = rest.split_at(open);
        out.push_str(prefix);
        let after = after.strip_prefix('%').unwrap_or_default();
        match after.find('%') {
            None => {
                out.push('%');
                out.push_str(after);
                rest = "";
                break;
            }
            Some(close) => {
                let (name, suffix) = after.split_at(close);
                let is_ident =
                    !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
                let value = if is_ident {
                    process(name).or_else(|| {
                        // Bound nesting even for an unusually long registry chain.
                        if expanding.len() >= 32
                            || expanding.iter().any(|var| var.eq_ignore_ascii_case(name))
                        {
                            return None;
                        }
                        let raw = registry(name)?;
                        expanding.push(name.to_owned());
                        let value =
                            expand_env_chars_with_lookup(&raw, process, registry, expanding);
                        expanding.pop();
                        Some(value)
                    })
                } else {
                    None
                };
                match value {
                    Some(value) => out.push_str(&value),
                    None => {
                        out.push('%');
                        out.push_str(name);
                        out.push('%');
                    }
                }
                rest = suffix.strip_prefix('%').unwrap_or_default();
            }
        }
    }
    out.push_str(rest);
    out
}

#[test]
fn expand_env_chars_resolves_nested_vars_and_guards_cycles() {
    let process = |name: &str| match name.to_ascii_uppercase().as_str() {
        "USERPROFILE" => Some(r"C:\Users\tester".into()),
        "OVERRIDE" => Some(r"D:\runtime".into()),
        _ => None,
    };
    let registry = |name: &str| match name.to_ascii_uppercase().as_str() {
        "PNPM_HOME" => Some(r"%LOCALAPPDATA%\pnpm".into()),
        "LOCALAPPDATA" => Some(r"%USERPROFILE%\AppData\Local".into()),
        "OVERRIDE" => Some(r"D:\registry".into()),
        "CYCLE_A" => Some("%CYCLE_B%".into()),
        "CYCLE_B" => Some("%cycle_a%".into()),
        _ => None,
    };
    let expanded = expand_env_chars_with_lookup(
        r"%pnpm_home%;%OVERRIDE%;%MISSING%;%CYCLE_A%;%PNPM_HOME%;unfinished%",
        &process,
        &registry,
        &mut Vec::new(),
    );
    assert_eq!(
        expanded,
        r"C:\Users\tester\AppData\Local\pnpm;D:\runtime;%MISSING%;%cycle_a%;C:\Users\tester\AppData\Local\pnpm;unfinished%"
    );
}
