//! CC Switch 4.0.63 commands/config.rs, `commands/tool_discovery.rs` and client file resolvers.
//! Detection checks locations only. It never runs client commands, installs tools or creates directories.
use super::{
    Agent, ApiFormat, Document, Kind, Path, PathBuf, Result, Value, json, open_code_file, opencode,
};
use crate::cc_switch::{
    apps::VisibleApps,
    locations::{
        Settings, dir_has_workbuddy_data, env_dir, has_shared_customizations, target_paths,
    },
};
use crate::routing::document::{ArrayFile, YamlFile};
use std::collections::BTreeSet;

pub(super) const DESKTOP_PROFILE: &str = "0a1c0fee-8fe2-43f6-a0fc-000000044175";

impl Agent {
    pub(in crate::routing) const fn available_in_release(self) -> bool {
        !matches!(
            self,
            Self::ClaudeDesktop | Self::Gemini | Self::Copilot | Self::Codebuddy | Self::Qoder
        )
    }

    pub(in crate::routing) const fn allows_default(self) -> bool {
        matches!(
            self,
            Self::Codex
                | Self::Opencode
                | Self::Pi
                | Self::Claude
                | Self::Gemini
                | Self::Agy
                | Self::GrokBuild
                | Self::Kimi
                | Self::Mcode
                | Self::OpenClaw
                | Self::Qoder
        )
    }

    pub(in crate::routing) fn inventory(home: &Path, saved: Option<&VisibleApps>) -> Vec<Value> {
        Self::inspect_clients(home, saved, !cfg!(test))
    }

    fn inspect_clients(home: &Path, saved: Option<&VisibleApps>, system: bool) -> Vec<Value> {
        let settings = Settings::read(home);
        let imported = settings
            .visible_apps
            .as_ref()
            .filter(|apps| Self::ALL.iter().any(|&app| apps.is_visible(app)));
        let enabled = saved.or(imported);
        let bins = command_dirs(home, system);
        Self::ordered(&settings.app_order)
            .into_iter()
            .map(|app| {
                let visible = enabled.is_none_or(|apps| apps.is_visible(app));
                app.describe(home, &settings, &bins, system, visible)
            })
            .collect()
    }

    fn describe(
        self,
        home: &Path,
        settings: &Settings,
        bins: &BTreeSet<PathBuf>,
        system: bool,
        visible: bool,
    ) -> Value {
        let installed = self.is_installed(home, bins, system);
        let formats = [
            ApiFormat::OpenAiResponses,
            ApiFormat::OpenAiChat,
            ApiFormat::Anthropic,
            ApiFormat::GeminiNative,
        ]
        .into_iter()
        .filter(|f| f.native_value(self).is_some())
        .collect::<Vec<_>>();
        let icon = match self {
            Self::ClaudeDesktop => "claude.svg".to_owned(),
            Self::Hermes | Self::ZCode => format!("{}.png", self.id()),
            _ => format!("{}.svg", self.id()),
        };
        let (detected, paths, roles, error) = match self.inspect(home, settings) {
            Ok((detected, paths, roles)) => (detected, paths, roles, None),
            Err(error) => (false, vec![], vec![], Some(error)),
        };
        json!({
            "id": self, "name": self.name(), "installed": installed, "icon": icon,
            "visible": visible, "formats": formats,
            "additive": self.spec().additive, "allowsDefault": self.allows_default(),
            "requiresDefault": matches!(self,Self::Gemini | Self::Agy | Self::GrokBuild),
            "restartToApply": self.spec().restart_to_apply,
            "paths": paths, "roles": roles, "detected": detected, "error": error,
        })
    }

    fn inspect(
        self,
        home: &Path,
        settings: &Settings,
    ) -> Result<(bool, Vec<PathBuf>, Vec<String>)> {
        let root = settings.directory(home, self)?;
        let files = self.config_files(&root)?;
        let mut detected = false;
        let mut display = Vec::new();
        for (path, kind) in &files {
            if matches!(kind, Kind::Yaml(YamlFile::DshCredentials)) {
                continue;
            }
            if path.try_exists().map_err(|e| e.to_string())? {
                if !path.is_file() {
                    return Err(format!("{} 不是配置文件", path.display()));
                }
                detected = true;
            }
            display.push(path.clone());
        }
        detected |= match self {
            Self::Codex => root.join("auth.json").is_file(),
            Self::Agy => {
                root.join("antigravity-cli/settings.json").is_file()
                    || root.join("antigravity").is_dir()
                    || has_shared_customizations(&root.join("config"))
            }
            Self::Copilot => root.is_dir(),
            Self::WorkBuddy => dir_has_workbuddy_data(&root),
            Self::Codebuddy => root.join("settings.json").is_file(),
            Self::Omp => root.join("config.yml").is_file() || root.join("config.yaml").is_file(),
            _ => false,
        };
        let roles = if self == Self::Opencode
            && let Some((path, kind)) = files.first()
            && path.is_file()
        {
            let doc = Document::load(path, *kind)?;
            opencode::role_names(&doc.value)
        } else {
            vec![]
        };
        Ok((detected, display, roles))
    }

    pub(in crate::routing) fn files(self, home: &Path) -> Result<Vec<(PathBuf, Kind)>> {
        self.config_files(&Settings::read(home).directory(home, self)?)
    }

    fn config_files(self, root: &Path) -> Result<Vec<(PathBuf, Kind)>> {
        let file = |name: &str, kind| (root.join(name), kind);
        let existing = |first: &str, second: &str| {
            if root.join(first).exists() || !root.join(second).exists() {
                root.join(first)
            } else {
                root.join(second)
            }
        };
        Ok(match self {
            Self::Codex => vec![
                file("config.toml", Kind::Toml),
                file("model-catalogs/ai_cove_turbo.json", Kind::Json),
            ],
            Self::Opencode => {
                let path = match env_dir("OPENCODE_CONFIG") {
                    Some(path)
                        if path.is_absolute()
                            && matches!(
                                path.extension().and_then(|v| v.to_str()),
                                Some("json" | "jsonc")
                            ) =>
                    {
                        path
                    }
                    Some(_) => return Err("OpenCode 配置路径无法安全识别".into()),
                    None => open_code_file(root)?,
                };
                vec![(path, Kind::Jsonc)]
            }
            Self::Pi => vec![
                file("models.json", Kind::Jsonc),
                file("settings.json", Kind::Jsonc),
            ],
            Self::Claude => vec![(existing("settings.json", "claude.json"), Kind::Json)],
            Self::Gemini => vec![file(".env", Kind::Env), file("settings.json", Kind::Json)],
            Self::ClaudeDesktop => claude_desktop_files(root)?,
            Self::GrokBuild | Self::Kimi => vec![file("config.toml", Kind::Toml)],
            Self::Agy => vec![file("config/config.json", Kind::Json)],
            Self::OpenClaw => vec![(
                env_dir("OPENCLAW_CONFIG_PATH").unwrap_or_else(|| root.join("openclaw.json")),
                Kind::Jsonc,
            )],
            Self::Hermes => vec![file("config.yaml", Kind::Yaml(YamlFile::Hermes))],
            Self::Omp => vec![(
                existing("models.yml", "models.yaml"),
                Kind::Yaml(YamlFile::Omp),
            )],
            Self::Mcode => vec![file("config.yaml", Kind::Yaml(YamlFile::Mcode))],
            Self::Dsh => {
                let mut paths = target_paths(root)
                    .into_iter()
                    .map(|path| (path, Kind::Yaml(YamlFile::DshProfile)))
                    .collect::<Vec<_>>();
                paths.insert(
                    0,
                    file(".credentials.yaml", Kind::Yaml(YamlFile::DshCredentials)),
                );
                paths
            }
            Self::Copilot => vec![(
                env_dir("COPILOT_PROVIDERS_CONFIG").unwrap_or_else(|| root.join("providers.json")),
                Kind::Arrays(ArrayFile::Copilot),
            )],
            Self::WorkBuddy | Self::Codebuddy => {
                vec![file("models.json", Kind::Arrays(ArrayFile::Buddy))]
            }
            Self::ZCode => vec![file(
                "v2/provider_config.json",
                Kind::Arrays(ArrayFile::Zcode),
            )],
            Self::Qoder => vec![file("settings.json", Kind::Jsonc)],
        })
    }

    fn is_installed(self, home: &Path, bins: &BTreeSet<PathBuf>, system: bool) -> bool {
        let commands: &[&str] = match self {
            Self::ClaudeDesktop | Self::WorkBuddy | Self::ZCode => &[],
            Self::Qoder => &["qodercli", "qoderclicn"],
            Self::GrokBuild => &["grok"],
            _ => &[self.id()],
        };
        let suffixes: &[&str] = if cfg!(windows) {
            &[".exe", ".cmd", ".bat"]
        } else {
            &[""]
        };
        if commands.iter().any(|command| {
            bins.iter().any(|dir| {
                suffixes
                    .iter()
                    .any(|suffix| executable(&dir.join(format!("{command}{suffix}"))))
            })
        }) {
            return true;
        }
        let bundles: &[&str] = match self {
            Self::ClaudeDesktop => &["Claude"],
            Self::Codex => &["Codex"],
            Self::Opencode => &["OpenCode", "OpenCode Desktop"],
            Self::Agy => &["Antigravity", "Antigravity 2"],
            Self::Dsh => &["DeepSeek Harness"],
            Self::Mcode => &["MiniMax Code", "MCode"],
            Self::WorkBuddy => &["WorkBuddy", "WorkBuddy AI"],
            Self::ZCode => &["ZCode"],
            _ => &[],
        };
        bundles.iter().any(|app| {
            let bundle = format!("{app}.app");
            home.join("Applications").join(&bundle).is_dir()
                || (system
                    && cfg!(target_os = "macos")
                    && Path::new("/Applications").join(bundle).is_dir())
                || (cfg!(windows)
                    && [
                        env_dir("LOCALAPPDATA").map(|p| p.join("Programs")),
                        env_dir("ProgramFiles"),
                    ]
                    .into_iter()
                    .flatten()
                    .any(|root| root.join(app).join(format!("{app}.exe")).is_file()))
        })
    }
}

fn executable(path: &Path) -> bool {
    let Ok(meta) = path.metadata() else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o111 == 0 {
            return false;
        }
    }
    meta.is_file()
}

fn command_dirs(home: &Path, system: bool) -> BTreeSet<PathBuf> {
    let mut paths = BTreeSet::new();
    if system {
        if let Some(path) = std::env::var_os("PATH") {
            paths.extend(std::env::split_paths(&path).filter(|path| path.is_absolute()));
        }
        #[cfg(windows)]
        crate::cc_switch::tool_discovery::extend_windows_cli_manager_search_paths(&mut paths);
        if !cfg!(windows) {
            paths.extend(["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"].map(PathBuf::from));
        }
    }
    for key in [
        "GROK_BIN_DIR",
        "OPENCODE_INSTALL_DIR",
        "XDG_BIN_DIR",
        "PNPM_HOME",
        "NVM_SYMLINK",
    ] {
        paths.extend(env_dir(key));
    }
    if let Some(root) = env_dir("MCODE_INSTALL_DIR") {
        paths.insert(root.join("bin"));
        paths.insert(root);
    }
    for part in [
        ".pi/agent/bin",
        ".gemini/bin",
        "Library/pnpm",
        "Library/pnpm/bin",
        ".local/share/pnpm/bin",
        ".local/bin",
        "bin",
        ".npm-global/bin",
        ".bun/bin",
        ".volta/bin",
        ".grok/bin",
        ".opencode/bin",
        ".local/share/mise/shims",
        ".minimax-code/bin",
        ".minimax-code",
        ".minimax/bin",
        ".hermes/venv/bin",
        ".gemini/antigravity-cli/bin",
        ".kimi/bin",
        ".cargo/bin",
        ".local/share/pnpm",
        "AppData/Roaming/npm",
        "scoop/shims",
    ] {
        paths.insert(home.join(part));
    }
    for versions in [".nvm/versions/node", ".local/share/mise/installs/node"] {
        if let Ok(entries) = home.join(versions).read_dir() {
            paths.extend(entries.flatten().map(|entry| entry.path().join("bin")));
        }
    }
    paths.retain(|dir| dir.is_absolute() && dir.is_dir());
    paths
}

fn claude_desktop_files(dir: &Path) -> Result<Vec<(PathBuf, Kind)>> {
    let root = if dir.ends_with("configLibrary") {
        dir.parent().ok_or("Claude Desktop 配置目录无效")?
    } else {
        dir
    };
    let (normal, third) = if root.ends_with("Claude-3p") || root.ends_with("Claude") {
        (
            root.with_file_name("Claude"),
            root.with_file_name("Claude-3p"),
        )
    } else if dir.ends_with("configLibrary") {
        (root.with_file_name("Claude"), root.to_path_buf())
    } else {
        (root.join("Claude"), root.join("Claude-3p"))
    };
    let library = third.join("configLibrary");
    Ok(vec![
        (normal.join("claude_desktop_config.json"), Kind::Json),
        (third.join("claude_desktop_config.json"), Kind::Json),
        (library.join(format!("{DESKTOP_PROFILE}.json")), Kind::Json),
        (
            library.join("_meta.json"),
            Kind::Arrays(ArrayFile::DesktopMeta),
        ),
    ])
}

#[test]
#[ignore = "opt-in read-only installation and config presence check"]
fn inspect_local_inventory() -> Result<()> {
    let home =
        PathBuf::from(std::env::var_os("TURBO_INVENTORY_HOME").ok_or("specify a home directory")?);
    if !home.is_absolute() || !home.is_dir() {
        return Err("需要已存在的绝对路径".into());
    }
    let clients = Agent::inspect_clients(&home, None, true);
    assert_eq!(clients.len(), 19);
    for app in &clients {
        eprintln!(
            "{}   installed={}   configured={}   visible={}   error={}",
            app["id"],
            app["installed"],
            app["detected"],
            app["visible"],
            app["error"].is_string()
        );
    }
    Ok(())
}
