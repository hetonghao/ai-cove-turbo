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
mod additive;
mod claude;
mod codex;
mod gateways;
mod gemini;
mod installed;
mod inventory;
mod opencode;
mod pi;
#[cfg(test)]
mod tests;

pub(crate) use crate::cc_switch::apps::AppType as Agent;
pub(super) use codex::bind_codex_proxy_placeholder;
#[cfg(test)]
pub(crate) use installed::ProviderSummary;
pub(crate) use installed::is_cove_address;
pub(super) use installed::{Inspection, Route};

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
pub(crate) struct CatalogOption {
    pub id: String,
    pub visible: bool,
    pub window: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Selection {
    #[serde(default)]
    pub native: bool,
    #[serde(default)]
    pub custom_order: bool,
    #[serde(default)]
    pub catalog_options: Vec<CatalogOption>,
    pub agent: Agent,
    #[serde(default)]
    pub websockets: bool,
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
impl Agent {
    // Exclusive clients have one live connection. An explicit assignment
    // replaces its automatic receipt atomically and keeps the original backup.
    pub(in crate::routing) fn native_id(self) -> String {
        if matches!(self, Self::Claude | Self::Gemini | Self::Agy | Self::Codex) {
            self.target_id("", Path::new(""))
        } else {
            format!("{}-native", self.id())
        }
    }
    fn target_id(self, source: &str, project: &Path) -> String {
        format!(
            "{}-{}",
            self.id(),
            digest(format!("{source}\\0{}", project.display()).as_bytes())
        )
    }
}
impl Selection {
    pub(crate) fn id(&self) -> String {
        if self.native {
            return self.agent.native_id();
        }
        let source = if self.agent.spec().additive {
            self.upstream_id.as_str()
        } else {
            ""
        };
        let project = self.project.as_deref().unwrap_or_else(|| Path::new(""));
        self.agent.target_id(source, project)
    }
    pub(crate) fn provider_id(&self) -> String {
        format!(
            "turbo-{}",
            self.id().chars().rev().take(12).collect::<String>()
        )
    }
    fn protocol_provider_id(&self, api: ApiFormat) -> String {
        let suffix = match api {
            ApiFormat::OpenAiChat => "chat",
            ApiFormat::OpenAiResponses => "responses",
            ApiFormat::Anthropic => "messages",
            ApiFormat::GeminiNative => "gemini",
        };
        format!("{}-{suffix}", self.provider_id())
    }
    pub(super) fn files(&self, home: &Path) -> Result<Vec<(PathBuf, Kind)>> {
        if self.native {
            return self.agent.native_files(home);
        }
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
    pub(super) fn update_catalog_options(
        &mut self,
        updates: Option<&[CatalogOption]>,
    ) -> Result<()> {
        if self.agent != Agent::Codex {
            if updates.is_some() {
                return Err("仅 Codex 支持目录覆盖".into());
            }
            return Ok(());
        }
        if let Some(updates) = updates {
            if updates.len() != self.models.len() {
                return Err("Codex 目录与所选模型不一致".into());
            }
            let mut order = BTreeMap::new();
            for (i, option) in updates.iter().enumerate() {
                self.model(&option.id)?;
                if option.window == Some(0) || order.insert(&option.id, i).is_some() {
                    return Err("请核对 Codex 窗口和排序".into());
                }
            }
            self.custom_order = self
                .models
                .iter()
                .map(|m| &m.candidate_id)
                .ne(updates.iter().map(|o| &o.id));
            self.models.sort_by_key(|m| order.get(&m.candidate_id));
            self.catalog_options = updates.to_vec();
        } else {
            self.catalog_options = self
                .models
                .iter()
                .map(|m| {
                    self.catalog_options
                        .iter()
                        .find(|o| o.id == m.candidate_id)
                        .cloned()
                        .unwrap_or_else(|| CatalogOption {
                            id: m.candidate_id.clone(),
                            visible: true,
                            window: None,
                        })
                })
                .collect();
        }
        Ok(())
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
            if !api.accepts_model(&m.raw_model_id) {
                return Err("该模型 ID 不能安全用作 Gemini 请求路径".into());
            }
            if api.native_value(self.agent).is_none() {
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
            if !self.agent.allows_default() {
                return Err(format!("请在 {} 中选择默认模型", self.agent.name()));
            }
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
            Agent::Agy => gateways::agy(
                self,
                docs.first_mut().ok_or("缺少 Antigravity 配置")?,
                base,
                token,
            ),
            Agent::GrokBuild => gateways::grok(
                self,
                docs.first_mut().ok_or("缺少 Grok Build 配置")?,
                base,
                token,
            ),
            Agent::ClaudeDesktop => gateways::claude_desktop(self, docs, base, token),
            Agent::Mcode
            | Agent::Dsh
            | Agent::Kimi
            | Agent::Omp
            | Agent::Copilot
            | Agent::WorkBuddy
            | Agent::Codebuddy
            | Agent::OpenClaw
            | Agent::Hermes
            | Agent::ZCode
            | Agent::Qoder => additive::project(self, docs, base, token),
        }
    }
}

fn api_base(base: &str, format: ApiFormat, pi: bool) -> String {
    match format {
        ApiFormat::GeminiNative => format!("{base}/v1beta"),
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
    url::Url::parse(value.trim_matches(['\'', '"'])).is_ok_and(|url| match url.host() {
        Some(url::Host::Ipv4(ip)) => ip.is_loopback() || ip.is_unspecified(),
        Some(url::Host::Ipv6(ip)) => {
            ip.is_loopback()
                || ip.is_unspecified()
                || ip.to_ipv4_mapped().is_some_and(|v| v.is_loopback())
        }
        Some(url::Host::Domain(name)) => {
            name.trim_end_matches('.') == "localhost"
                || name.trim_end_matches('.').ends_with(".localhost")
        }
        None => false,
    })
}
