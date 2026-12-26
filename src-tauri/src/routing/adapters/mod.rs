use super::{
    ApiFormat, Result,
    candidates::Candidate,
    digest,
    document::{Document, Kind},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
};
mod claude;
mod codex;
mod gemini;
mod opencode;
mod pi;
#[cfg(test)]
mod tests;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Agent {
    Codex,
    Opencode,
    Pi,
    Claude,
    Gemini,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Dialect {
    #[default]
    Auto,
    V1,
    V2,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Selection {
    pub agent: Agent,
    pub upstream_id: String,
    pub models: Vec<Candidate>,
    pub default_id: Option<String>,
    #[serde(default)]
    pub roles: BTreeMap<String, String>,
    #[serde(default)]
    pub project: Option<PathBuf>,
    #[serde(default)]
    pub dialect: Dialect,
}

impl Agent {
    pub const ALL: [Self; 5] = [
        Self::Codex,
        Self::Opencode,
        Self::Pi,
        Self::Claude,
        Self::Gemini,
    ];
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Codex => "Codex",
            Self::Opencode => "OpenCode",
            Self::Pi => "Pi",
            Self::Claude => "Claude Code",
            Self::Gemini => "Gemini CLI",
        }
    }
    pub(crate) fn id(self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::Opencode => "opencode",
            Self::Pi => "pi",
            Self::Claude => "claude",
            Self::Gemini => "gemini",
        }
    }
    pub(crate) fn files(self, home: &Path) -> Result<Vec<(PathBuf, Kind)>> {
        let dir = |key: &str, default: &str| -> Result<PathBuf> {
            let mut root = home.join(default);
            if !cfg!(test)
                && let Some(value) = std::env::var_os(key).filter(|v| !v.is_empty())
            {
                root = value.into();
            }
            if !root.is_absolute() {
                return Err(format!("{key} 需要使用绝对路径"));
            }
            Ok(root)
        };
        Ok(match self {
            Self::Codex => vec![
                (home.join(".codex/config.toml"), Kind::Toml),
                (crate::catalog::fixed_catalog_path(home), Kind::Json),
            ],
            Self::Opencode => {
                let root = dir("XDG_CONFIG_HOME", ".config")?.join("opencode");
                let mut path = open_code_file(&root)?;
                if !cfg!(test)
                    && let Some(value) =
                        std::env::var_os("OPENCODE_CONFIG").filter(|v| !v.is_empty())
                {
                    path = PathBuf::from(value);
                    if !path.is_absolute()
                        || !matches!(
                            path.extension().and_then(|v| v.to_str()),
                            Some("json" | "jsonc")
                        )
                    {
                        return Err("OpenCode 配置路径无法安全识别".into());
                    }
                }
                vec![(path, Kind::Jsonc)]
            }
            Self::Pi => {
                let root = dir("PI_CODING_AGENT_DIR", ".pi/agent")?;
                vec![
                    (root.join("models.json"), Kind::Jsonc),
                    (root.join("settings.json"), Kind::Jsonc),
                ]
            }
            Self::Claude => vec![(
                dir("CLAUDE_CONFIG_DIR", ".claude")?.join("settings.json"),
                Kind::Json,
            )],
            Self::Gemini => vec![
                (home.join(".gemini/.env"), Kind::Env),
                (home.join(".gemini/settings.json"), Kind::Json),
            ],
        })
    }
}
// CC Switch opencode_config.rs:67–75, MIT © 2025 Jason Young. Do not guess between two active files.
fn open_code_file(dir: &Path) -> Result<PathBuf> {
    let json = dir.join("opencode.json");
    let jsonc = dir.join("opencode.jsonc");
    if jsonc.try_exists().map_err(|e| e.to_string())? {
        if json.exists() {
            return Err("OpenCode 同时存在两份配置，请先确认生效路径或仅导出".into());
        }
        return Ok(jsonc);
    }
    Ok(json)
}
impl Selection {
    pub(crate) fn id(&self) -> String {
        let source = if matches!(self.agent, Agent::Pi | Agent::Opencode) {
            self.upstream_id.as_str()
        } else {
            ""
        };
        let project = self.project.as_deref().unwrap_or(Path::new(""));
        format!(
            "{}-{}",
            self.agent.id(),
            digest(format!("{source}\\0{}", project.display()).as_bytes())
        )
    }
    pub(crate) fn provider_id(&self) -> String {
        format!(
            "turbo-{}",
            self.id().chars().rev().take(12).collect::<String>()
        )
    }
    pub(crate) fn files(&self, home: &Path) -> Result<Vec<(PathBuf, Kind)>> {
        let mut files = self.agent.files(home)?;
        if let Some(project) = &self.project {
            if self.agent != Agent::Opencode || !project.is_absolute() || !project.is_dir() {
                return Err("项目偏好需要已存在的 OpenCode 项目绝对路径".into());
            }
            let path = open_code_file(project)?;
            if files.iter().any(|(p, _)| p == &path) {
                return Err("项目路径与用户配置重复".into());
            }
            files.push((path, Kind::Jsonc));
        }
        Ok(files)
    }
    pub(crate) fn documents(&self, home: &Path, export: bool) -> Result<Vec<Document>> {
        self.files(home)?
            .into_iter()
            .map(|(path, kind)| {
                if export {
                    Document::blank(&path, kind)
                } else {
                    Document::load(&path, kind)
                }
            })
            .collect()
    }
    pub(crate) fn model(&self, id: &str) -> Result<&Candidate> {
        self.models
            .iter()
            .find(|m| m.candidate_id == id)
            .ok_or_else(|| "默认项或角色仍在使用被移除的模型，请先重新分配".into())
    }
    pub(crate) fn validate(&self) -> Result<()> {
        if self.models.is_empty() {
            return Err("请至少选择一个候选，或使用解除接入".into());
        }
        let mut seen = HashSet::new();
        for m in &self.models {
            if m.upstream_id != self.upstream_id || !seen.insert(&m.raw_model_id) {
                return Err("模型必须来自所选上游且不能重复".into());
            }
            if m.raw_model_id.is_empty()
                || m.raw_model_id
                    .split('/')
                    .any(|s| matches!(s, "" | "." | ".."))
                || m.raw_model_id
                    .chars()
                    .any(|c| c.is_whitespace() || c.is_control() || "$%!#?{}\\\"'`".contains(c))
            {
                return Err("该模型 ID 无法安全写入客户端配置".into());
            }
            let api = m
                .api_format
                .ok_or_else(|| format!("请先为 {} 选择 API 端点", m.raw_model_id))?;
            let required = match self.agent {
                Agent::Codex => Some(ApiFormat::OpenAiResponses),
                Agent::Claude => Some(ApiFormat::Anthropic),
                Agent::Gemini => Some(ApiFormat::GeminiNative),
                _ => None,
            };
            if required.is_some_and(|r| r != api) {
                return Err(format!(
                    "{} 不支持 {}，请保留原配置或换用兼容模型",
                    self.agent.name(),
                    api.endpoint(&m.raw_model_id)
                ));
            }
            if self.agent == Agent::Claude
                && crate::catalog::CatalogModel::is_gpt_like_slug(&m.raw_model_id)
            {
                return Err("Claude Code 需要受支持的 Claude 模型".into());
            }
        }
        if let Some(id) = &self.default_id {
            self.model(id)?;
        }
        for (role, id) in &self.roles {
            self.model(id)?;
            if role.is_empty()
                || role.chars().any(char::is_control)
                || !matches!(self.agent, Agent::Claude | Agent::Codex | Agent::Opencode)
            {
                return Err("该智能体不支持指定角色".into());
            }
        }
        Ok(())
    }
    pub(crate) fn project_into(
        &self,
        docs: &mut [Document],
        base: &str,
        token: &str,
    ) -> Result<()> {
        self.validate()?;
        match self.agent {
            Agent::Pi => pi::project(self, docs, base, token),
            Agent::Opencode => opencode::project(self, docs, base, token),
            Agent::Claude => claude::project(self, docs, base, token),
            Agent::Gemini => gemini::project(self, docs, base, token),
            Agent::Codex => codex::project(self, docs, base, token),
        }
    }
}

fn api_base(base: &str, format: ApiFormat, pi: bool) -> String {
    match format {
        ApiFormat::GeminiNative => base.into(),
        ApiFormat::Anthropic if pi => base.into(),
        _ => format!("{base}/v1"),
    }
}

fn ensure_free(doc: &Value, section: &str, key: &str) -> Result<()> {
    if let Some(value) = doc.get(section) {
        let map = value
            .as_object()
            .ok_or("供应商配置格式不兼容，已保留原文件")?;
        if map.contains_key(key) {
            return Err("此供应商标识已由其他工具使用，未覆盖".into());
        }
    }
    Ok(())
}

fn external_proxy(value: &str) -> bool {
    url::Url::parse(value)
        .ok()
        .is_some_and(|url| matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]")))
}
