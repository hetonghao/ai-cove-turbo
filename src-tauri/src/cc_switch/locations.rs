//! Read-only parts of CC Switch v4.0.63's directoryApps.ts, settings.rs,
//! `commands/{config,tool_discovery}.rs` and individual client resolvers. MIT © 2025 Jason Young.
use super::apps::{AppType, VisibleApps};
use serde::Deserialize;
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct Settings {
    pub(crate) visible_apps: Option<VisibleApps>,
    pub(crate) app_order: Vec<String>,
    qoder_edition: Option<String>,
    workbuddy_edition: Option<String>,
    #[serde(skip)]
    dirs: BTreeMap<String, PathBuf>,
}

impl Settings {
    // Never open the provider database, key store or live-state file.
    pub(crate) fn read(home: &Path) -> Self {
        let path = home.join(".cc-switch/settings.json");
        let Ok(meta) = path.symlink_metadata() else {
            return Self::default();
        };
        if !meta.is_file() || meta.len() > 1024 * 1024 {
            return Self::default();
        }
        let Some(data) = std::fs::read(path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        else {
            return Self::default();
        };
        let mut dirs = BTreeMap::new();
        if let Some(map) = data.as_object() {
            for (key, value) in map.iter().filter(|(k, _)| k.ends_with("ConfigDir")) {
                if let Some(dir) = value.as_str().map(str::trim).filter(|v| !v.is_empty()) {
                    dirs.insert(
                        key.clone(),
                        dir.strip_prefix("~/")
                            .map_or_else(|| PathBuf::from(dir), |p| home.join(p)),
                    );
                }
            }
        }
        let mut settings: Self = serde_json::from_value(data).unwrap_or_default();
        settings.dirs = dirs;
        settings
    }
    pub(crate) fn directory(&self, home: &Path, app: AppType) -> Result<PathBuf, String> {
        let native = |key: &str, env: &str, default: &str| {
            self.dirs
                .get(key)
                .cloned()
                .or_else(|| env_dir(env))
                .unwrap_or_else(|| home.join(default))
        };
        let path = match app {
            AppType::Claude => native("claudeConfigDir", "CLAUDE_CONFIG_DIR", ".claude"),
            AppType::ClaudeDesktop => self
                .dirs
                .get("claudeDesktopConfigDir")
                .cloned()
                .unwrap_or_else(|| {
                    if cfg!(target_os = "macos") {
                        home.join("Library/Application Support")
                    } else if cfg!(windows) {
                        env_dir("LOCALAPPDATA").unwrap_or_else(|| home.join("AppData/Local"))
                    } else {
                        env_dir("XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config"))
                    }
                }),
            AppType::Codex => native("codexConfigDir", "CODEX_HOME", ".codex"),
            AppType::Gemini => self
                .dirs
                .get("geminiConfigDir")
                .cloned()
                .unwrap_or_else(|| {
                    env_dir("GEMINI_CLI_HOME")
                        .unwrap_or_else(|| home.to_path_buf())
                        .join(".gemini")
                }),
            AppType::GrokBuild => native("grokConfigDir", "GROK_HOME", ".grok"),
            AppType::Opencode => self
                .dirs
                .get("opencodeConfigDir")
                .cloned()
                .or_else(|| env_dir("OPENCODE_CONFIG_DIR"))
                .unwrap_or_else(|| {
                    env_dir("XDG_CONFIG_HOME")
                        .unwrap_or_else(|| home.join(".config"))
                        .join("opencode")
                }),
            AppType::OpenClaw => native("openclawConfigDir", "OPENCLAW_STATE_DIR", ".openclaw"),
            AppType::Hermes => self
                .dirs
                .get("hermesConfigDir")
                .cloned()
                .or_else(|| env_dir("HERMES_HOME"))
                .unwrap_or_else(|| {
                    if cfg!(windows) {
                        env_dir("LOCALAPPDATA")
                            .unwrap_or_else(|| home.join("AppData/Local"))
                            .join("hermes")
                    } else {
                        home.join(".hermes")
                    }
                }),
            AppType::Pi => native("piConfigDir", "PI_CODING_AGENT_DIR", ".pi/agent"),
            AppType::Mcode => self
                .dirs
                .get("mcodeConfigDir")
                .cloned()
                .or_else(|| env_dir("MINIMAX_DATA_DIR"))
                .or_else(|| env_dir("MAVIS_DATA_DIR"))
                .unwrap_or_else(|| home.join(".minimax")),
            AppType::Kimi => native("kimiConfigDir", "KIMI_CODE_HOME", ".kimi-code"),
            AppType::Dsh => native("dshConfigDir", "DSH_HOME", ".dsh"),
            AppType::Agy => self
                .dirs
                .get("agyConfigDir")
                .map_or_else(|| home.join(".gemini"), |p| agy_root_from_override(p)),
            AppType::Omp => match self.dirs.get("ompConfigDir") {
                Some(dir) => dir.clone(),
                None => omp_agent_dir(home)?,
            },
            AppType::Copilot => native("copilotConfigDir", "COPILOT_HOME", ".copilot"),
            AppType::WorkBuddy => {
                let mut cn = native("workbuddyConfigDir", "WORKBUDDY_CONFIG_DIR", ".workbuddy");
                let mut global = native(
                    "workbuddyAiConfigDir",
                    "WORKBUDDY_AI_CONFIG_DIR",
                    ".workbuddy-ai",
                );
                if cn.ends_with(".workbuddy-ai") {
                    if !self.dirs.contains_key("workbuddyAiConfigDir")
                        && env_dir("WORKBUDDY_AI_CONFIG_DIR").is_none()
                    {
                        global = cn;
                    }
                    cn = home.join(".workbuddy");
                }
                match self.workbuddy_edition.as_deref() {
                    Some("global" | "ai") => global,
                    None if !dir_has_workbuddy_data(&cn) && dir_has_workbuddy_data(&global) => {
                        global
                    }
                    _ => cn,
                }
            }
            AppType::Codebuddy => {
                native("codebuddyConfigDir", "CODEBUDDY_CONFIG_DIR", ".codebuddy")
            }
            AppType::ZCode => self
                .dirs
                .get("zcodeConfigDir")
                .cloned()
                .unwrap_or_else(|| home.join(".zcode")),
            AppType::Qoder => {
                let cn = native("qoderCnConfigDir", "QODERCN_CONFIG_DIR", ".qoder-cn");
                let global = native("qoderConfigDir", "QODER_CONFIG_DIR", ".qoder");
                match self.qoder_edition.as_deref() {
                    Some("global") => global,
                    None if !cn.is_dir()
                        && (global.is_dir()
                            || self.dirs.contains_key("qoderConfigDir")
                            || env_dir("QODER_CONFIG_DIR").is_some()) =>
                    {
                        global
                    }
                    _ => cn,
                }
            }
        };
        if !path.is_absolute()
            || path
                .components()
                .any(|part| matches!(part, std::path::Component::ParentDir))
        {
            return Err(format!("{} 配置目录需要使用绝对路径", app.name()));
        }
        Ok(path)
    }
}

pub(crate) fn env_dir(key: &str) -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }
    std::env::var_os(key)
        .filter(|v| !v.to_string_lossy().trim().is_empty())
        .map(PathBuf::from)
}

fn omp_agent_dir(home: &Path) -> Result<PathBuf, String> {
    let profile = env_dir("OMP_PROFILE").or_else(|| env_dir("PI_PROFILE"));
    let config = env_dir("PI_CONFIG_DIR").unwrap_or_else(|| PathBuf::from(".omp"));
    let root = home.join(
        config
            .to_string_lossy()
            .trim_start_matches(std::path::MAIN_SEPARATOR),
    );
    if let Some(name) = normalize_profile(profile.as_deref().and_then(Path::to_str))? {
        return Ok(root.join("profiles").join(name).join("agent"));
    }
    Ok(env_dir("PI_CODING_AGENT_DIR")
        .filter(|path| {
            env_dir("PI_PROFILE")
                .is_none_or(|name| *path != root.join("profiles").join(name).join("agent"))
        })
        .unwrap_or_else(|| root.join("agent")))
}

// agy_config.rs
fn agy_root_from_override(dir: &Path) -> PathBuf {
    let is_subdir = dir
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| matches!(name, "antigravity-cli" | "antigravity" | "config"));
    if is_subdir {
        if let Some(parent) = dir.parent().filter(|parent| !parent.as_os_str().is_empty()) {
            return parent.to_path_buf();
        }
    }
    dir.to_path_buf()
}

// agy_config.rs
pub(crate) fn has_shared_customizations(dir: &Path) -> bool {
    if !dir.is_dir() {
        return false;
    }
    ["config.json", "mcp_config.json", "AGENTS.md"]
        .iter()
        .any(|file| dir.join(file).is_file())
        || ["skills", "plugins"]
            .iter()
            .any(|sub| dir.join(sub).is_dir())
}

// workbuddy_config.rs
pub(crate) fn dir_has_workbuddy_data(dir: &Path) -> bool {
    if !dir.is_dir() {
        return false;
    }
    ["models.json", "mcp.json", "keyblob"]
        .iter()
        .any(|file| dir.join(file).is_file())
        || ["storage", "wbipc", "projects", "skills"]
            .iter()
            .any(|sub| dir.join(sub).is_dir())
}

// omp_config.rs
fn normalize_profile(raw: Option<&str>) -> Result<Option<String>, String> {
    let name = raw.unwrap_or_default().trim();
    if name.is_empty() || name == "default" {
        return Ok(None);
    }
    let reserved = name
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    let reserved_device = matches!(reserved.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (reserved.len() == 4
            && (reserved.starts_with("COM") || reserved.starts_with("LPT"))
            && reserved.as_bytes().get(3).is_some_and(u8::is_ascii_digit));
    if name.len() > 64
        || !name
            .as_bytes()
            .first()
            .is_some_and(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        || !name
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"._-".contains(&c))
        || name.ends_with('.')
        || reserved_device
    {
        return Err(format!("Oh My Pi 配置名称无效 {name}"));
    }
    Ok(Some(name.to_string()))
}

// dsh_config.rs
fn path_identity(path: &Path) -> PathBuf {
    let Some(name) = path.file_name() else {
        return path.to_path_buf();
    };
    match path.parent().map(fs::canonicalize) {
        Some(Ok(parent)) => parent.join(name),
        _ => path.to_path_buf(),
    }
}

const TARGET_PROFILES: [&str; 4] = ["web", "desktop", "headless", "acp"];
const DISPLAY_PROFILES: [&str; 2] = ["web", "desktop"];
pub(crate) fn target_paths(root: &Path) -> Vec<PathBuf> {
    let mut seen: Vec<PathBuf> = Vec::new();
    let mut paths = TARGET_PROFILES
        .iter()
        .filter_map(|name| {
            let path = root.join("profiles").join(name).join("cordis.patch.yml");
            (DISPLAY_PROFILES.contains(name) || path.exists()).then_some(path)
        })
        .collect::<Vec<_>>();
    // DSH can make web a link to desktop. Prefer the actual known profile
    // when deduplicating, without granting write access through arbitrary links.
    paths.sort_by_key(|path| path.parent().is_some_and(Path::is_symlink));
    paths
        .into_iter()
        .filter(|path| {
            let identity = path_identity(path);
            if seen.contains(&identity) {
                return false;
            }
            seen.push(identity);
            true
        })
        .collect()
}

#[test]
fn config_status_recognizes_shared_customizations_without_cli_or_desktop_dir() -> std::io::Result<()>
{
    let tmp = tempfile::tempdir()?;
    let shared = tmp.path().join("config");
    fs::create_dir_all(&shared)?;
    assert!(!has_shared_customizations(&shared));
    fs::write(shared.join("mcp_config.json"), "{}")?;
    assert!(has_shared_customizations(&shared));
    Ok(())
}
