use super::{ApiFormat, Result, digest, read_json, save_json};
use serde::{Deserialize, Serialize};
use serde_json::Value;
#[cfg(test)]
use std::fs;
use std::{
    collections::{BTreeMap, HashSet},
    path::Path,
};

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct Candidate {
    #[allow(clippy::struct_field_names)] // Shared IPC name with defaultId and upstreamId.
    pub candidate_id: String,
    pub upstream_id: String,
    pub raw_model_id: String,
    pub display_name: String,
    pub description: String,
    pub api_format: Option<ApiFormat>,
    pub advertised_formats: Vec<String>,
    pub context_window: Option<u64>,
    pub input_modalities: Vec<String>,
    pub reasoning_levels: Vec<String>,
    pub reasoning: Option<String>,
    pub tools: Option<bool>,
    pub source: String,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

impl Candidate {
    pub(crate) fn from_entry(upstream: &str, id: &str, entry: &Value, source: &str) -> Self {
        let text = |name: &str| entry.get(name).and_then(Value::as_str).map(str::to_owned);
        let strings = |name: &str| {
            entry
                .get(name)
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|v| v.as_str().or_else(|| v.get("effort")?.as_str()))
                .map(str::to_owned)
                .collect::<Vec<_>>()
        };
        let advertised_formats = strings("supported_endpoint_types");
        let api_format = match advertised_formats.as_slice() {
            [one] => ApiFormat::parse(one).ok(),
            _ => None,
        };
        Self {
            candidate_id: Self::id(upstream, id),
            upstream_id: upstream.to_owned(),
            raw_model_id: id.to_owned(),
            display_name: text("display_name")
                .or_else(|| text("displayName"))
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| id.to_owned()),
            api_format,
            advertised_formats,
            context_window: entry
                .get("context_window")
                .or_else(|| entry.get("inputTokenLimit"))
                .and_then(Value::as_u64),
            input_modalities: strings("input_modalities"),
            reasoning_levels: strings("supported_reasoning_levels"),
            reasoning: text("default_reasoning_level"),
            tools: entry
                .get("supports_parallel_tool_calls")
                .and_then(Value::as_bool),
            source: source.to_owned(),
            description: text("description").unwrap_or_default(),
            extra: BTreeMap::new(),
        }
    }
    fn id(upstream: &str, id: &str) -> String {
        digest(format!("{upstream}\0{id}").as_bytes())
    }
    pub(crate) fn validate(&mut self) -> Result<()> {
        self.raw_model_id = self.raw_model_id.trim().to_owned();
        let id = &self.raw_model_id;
        if id.is_empty()
            || id.chars().any(char::is_control)
            || self.upstream_id.is_empty()
            || self.upstream_id.chars().any(char::is_control)
        {
            return Err("请填写上游和有效的模型 ID".into());
        }
        if self.context_window == Some(0) {
            return Err("上下文窗口必须大于零".into());
        }
        if let Some(effort) = &self.reasoning
            && !self.reasoning_levels.is_empty()
            && !self.reasoning_levels.contains(effort)
        {
            return Err("所选推理档位不在模型支持范围内".into());
        }
        self.candidate_id = Self::id(&self.upstream_id, id);
        if self.display_name.trim().is_empty() {
            self.display_name = id.clone();
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Catalog {
    schema_version: u32,
    pub revision: u64,
    pub models: Vec<Candidate>,
    pub legacy_digest: Option<String>,
    #[serde(default)]
    pub(super) pending_legacy: bool,
    #[serde(flatten)]
    extra: BTreeMap<String, Value>,
}
impl Catalog {
    pub(super) fn sort_models(&self, models: &mut [Candidate]) {
        let positions = self
            .models
            .iter()
            .enumerate()
            .map(|(position, row)| (row.candidate_id.as_str(), position))
            .collect::<BTreeMap<_, _>>();
        // A removed candidate keeps its applied settings and relative position at the end.
        models.sort_by_key(|m| {
            positions
                .get(m.candidate_id.as_str())
                .copied()
                .unwrap_or(usize::MAX)
        });
    }

    pub(super) const fn empty() -> Self {
        Self {
            schema_version: 1,
            revision: 0,
            models: vec![],
            legacy_digest: None,
            pending_legacy: false,
            extra: BTreeMap::new(),
        }
    }
    pub(super) fn read(path: &Path) -> Result<Option<Self>> {
        let Some(book) = read_json::<Self>(path)? else {
            return Ok(None);
        };
        if book.schema_version != 1 {
            return Err("模型候选由其他版本写入，已保留原文件".into());
        }
        let mut seen = HashSet::new();
        for model in &book.models {
            if model.candidate_id != Candidate::id(&model.upstream_id, &model.raw_model_id)
                || !seen.insert(&model.candidate_id)
            {
                return Err("模型候选标识重复或无效，已保留原文件".into());
            }
        }
        Ok(Some(book))
    }
    pub(super) fn deferred(path: &Path) -> Result<Self> {
        if let Some(book) = Self::read(path)? {
            return Ok(book);
        }
        let book = Self {
            pending_legacy: true,
            ..Self::empty()
        };
        save_json(path, &book)?;
        Ok(book)
    }
    pub(crate) fn open(path: &Path, legacy: &Path, source: &str) -> Result<Self> {
        let mut book = match Self::read(path)? {
            Some(book) if !book.pending_legacy => return Ok(book),
            Some(book) => book,
            None => Self::empty(),
        };
        if let Some(bytes) = super::transaction::read_current(legacy)? {
            let doc: Value = serde_json::from_slice(&bytes)
                .map_err(|_| "旧版候选文件损坏，请先修复 Codex 目录")?;
            let rows = doc
                .get("models")
                .and_then(Value::as_array)
                .ok_or("无法识别旧版模型目录")?;
            let mut seen = HashSet::new();
            for row in rows {
                let id = row
                    .get("slug")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
                    .ok_or("旧版候选缺少模型 ID")?;
                if !seen.insert(id) {
                    return Err(format!("旧版目录中有重复模型 {id}，请先修复目录"));
                }
                let mut item = Candidate::from_entry(source, id, row, "legacy");
                item.api_format = Some(ApiFormat::OpenAiResponses);
                if !book
                    .models
                    .iter()
                    .any(|m| m.candidate_id == item.candidate_id)
                {
                    book.models.push(item);
                }
            }
            book.legacy_digest = Some(digest(&bytes));
        } else if book.pending_legacy {
            return Err("旧目录暂时不可用，已保留现有模型候选".into());
        }
        if book.pending_legacy {
            book.revision = book.revision.checked_add(1).ok_or("版本超限")?;
            book.pending_legacy = false;
        }
        save_json(path, &book)?;
        Ok(book)
    }
    // Candidates are preferences, not authorization. Keep the user's list even
    // if it came from an old source. Never retarget a live binding or its key.
    pub(super) fn unified(self, path: &Path) -> Result<Self> {
        if self.models.iter().all(|m| m.upstream_id == super::PRESET) {
            return Ok(self);
        }
        let mut seen = self
            .models
            .iter()
            .filter(|m| m.upstream_id == super::PRESET)
            .map(|m| m.raw_model_id.clone())
            .collect::<HashSet<_>>();
        let mut models = Vec::new();
        for mut model in self.models.clone() {
            if model.upstream_id != super::PRESET {
                if !seen.insert(model.raw_model_id.clone()) {
                    continue;
                }
                super::PRESET.clone_into(&mut model.upstream_id);
                model.advertised_formats.clear();
            }
            models.push(model);
        }
        let backup = path.with_file_name("candidates.before-ai-cove.json");
        if !backup.exists() {
            save_json(&backup, &self)?;
        }
        self.replace(path, self.revision, models)
    }
    pub(super) fn check_current(&self, path: &Path) -> Result<()> {
        if read_json::<Self>(path)?.as_ref() != Some(self) {
            return Err("候选清单已被外部修改，请刷新后再操作".into());
        }
        Ok(())
    }
    pub(crate) fn replace(
        &self,
        path: &Path,
        revision: u64,
        mut models: Vec<Candidate>,
    ) -> Result<Self> {
        self.check_current(path)?;
        if self.revision != revision {
            return Err("候选清单已更新，请刷新后再保存".into());
        }
        let mut ids = HashSet::new();
        for item in &mut models {
            item.validate()?;
            if !ids.insert(&item.candidate_id) {
                return Err(format!("该上游已添加 {}", item.raw_model_id));
            }
        }
        if self.models == models {
            return Ok(self.clone());
        }
        let next = Self {
            revision: revision.checked_add(1).ok_or("版本超限")?,
            models,
            ..self.clone()
        };
        save_json(path, &next)?;
        Ok(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn candidate_migration_preserves_legacy_and_removal() -> Result<()> {
        let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
        let path = tmp.path().join("candidates.json");
        let legacy = tmp.path().join("ai_cove_turbo.json");
        let rows:Vec<_>=(0..15).map(|i| json!({"slug":format!("Model-{i}"),"display_name":format!("Model {i}"),"context_window":872_000,"extension":"keep","visibility":if i<4 {"list"}else{"hide"}})).collect();
        let original = json!({"models":rows}).to_string();
        fs::write(&legacy, &original).map_err(|e| e.to_string())?;
        let book = Catalog::open(&path, &legacy, "ai-cove")?;
        assert_eq!(book.models.len(), 15);
        let mut next = book.models.clone();
        next.remove(0);
        next.first_mut().ok_or("empty")?.api_format = Some(ApiFormat::OpenAiChat);
        let saved = book.replace(&path, book.revision, next)?;
        assert!(book.replace(&path, book.revision, vec![]).is_err());
        let again = Catalog::open(&path, &legacy, "ai-cove")?;
        assert_eq!(again.models, saved.models);
        assert_eq!(again.models.len(), 14);
        assert_eq!(
            again.models.first().map(|m| m.raw_model_id.as_str()),
            Some("Model-1")
        );
        assert_eq!(
            fs::read_to_string(legacy).map_err(|e| e.to_string())?,
            original
        );
        Ok(())
    }
}

#[test]
fn discovery_filters_image_generation_by_endpoint_before_name() -> Result<()> {
    let doc = serde_json::json!({"data":[
        {"id":"gpt-image-1"},
        {"id":"GPT-IMAGE-mini", "supported_endpoint_types":["  "]},
        {"id":"vendor/gpt-image-x", "supported_endpoint_types":[]},
        {"id":"draw", "supported_endpoint_types":["image-generation", "openai"]},
        {"id":"other", "supported_endpoint_types":["/v1/images/generations"]},
        {"id":"art", "endpoint":"https://api.ai-cove.com/v1/images/generations/"},
        {"id":"gpt-image-custom", "supported_endpoint_types":["unknown"]},
        {"id":"gpt-image-chat", "supported_endpoint_types":["openai"]},
        {"id":"gpt-image-multi", "supported_endpoint_types":["openai-response", "openai"]},
        {"id":"gpt-image-reader", "endpoint":"/v1/responses"},
        {"id":"gpt-image-declared", "apiFormat":"new-protocol"},
        {"id":"render", "endpoints":[{"path":"/v1/images/generations"}]},
        {"id":"writer", "input_modalities":["text", "image"]},
        {"id":"other-gpt-image-1"}
    ]});
    let rows = discovered("ai-cove", &doc)?;
    assert_eq!(
        rows.iter()
            .map(|m| m.raw_model_id.as_str())
            .collect::<Vec<_>>(),
        [
            "gpt-image-custom",
            "gpt-image-chat",
            "gpt-image-multi",
            "gpt-image-reader",
            "gpt-image-declared",
            "writer",
            "other-gpt-image-1"
        ]
    );
    assert_eq!(
        rows.get(1).and_then(|r| r.api_format),
        Some(ApiFormat::OpenAiChat)
    );
    Ok(())
}

#[test]
fn discovery_retains_formats_without_adding_candidates() -> Result<()> {
    let ambiguous = discovered(
        "another",
        &serde_json::json!({"models":[{"slug":"writer"}]}),
    )?;
    assert_eq!(ambiguous[0].api_format, None);
    let doc = serde_json::json!({"data":[{"id":"one","supported_endpoint_types":["openai-response","openai"]},{"id":"two","supported_endpoint_types":["openai"]},{"id":"three","supported_endpoint_types":["alien"]}]});
    let rows = discovered("server", &doc)?;
    assert_eq!(rows.len(), 3);
    assert_eq!(rows.first().and_then(|r| r.api_format), None);
    assert_eq!(
        rows.get(1).and_then(|r| r.api_format),
        Some(ApiFormat::OpenAiChat)
    );
    assert_eq!(
        rows.last().map(|r| r.advertised_formats.clone()),
        Some(vec!["alien".to_string()])
    );
    let google = discovered(
        "alt",
        &serde_json::json!({"models":[{"name":"models/gemini-sample","inputTokenLimit":65536}]}),
    )?;
    assert_eq!(
        google.first().map(|m| m.raw_model_id.as_str()),
        Some("gemini-sample")
    );
    Ok(())
}

pub(super) fn discovered(upstream: &str, doc: &Value) -> Result<Vec<Candidate>> {
    let rows = doc
        .get("data")
        .or_else(|| doc.get("models"))
        .and_then(Value::as_array)
        .ok_or("无法识别该上游的模型列表，可手动添加")?;
    let mut ids = HashSet::new();
    Ok(rows
        .iter()
        .filter_map(|row| {
            let id = row
                .get("id")
                .or_else(|| row.get("slug"))
                .or_else(|| row.get("name"))?
                .as_str()?
                .trim();
            let google =
                row.get("name").is_some() && row.get("id").is_none() && id.starts_with("models/");
            let id = if google {
                id.strip_prefix("models/")?
            } else {
                id
            };
            if id.is_empty()
                || crate::catalog_discovery::image_generation(id, row)
                || !ids.insert(id)
            {
                return None;
            }
            let mut entry = Candidate::from_entry(upstream, id, row, "discovery");
            if entry.advertised_formats.is_empty() {
                if google {
                    entry.api_format = Some(ApiFormat::GeminiNative);
                } else if row.get("type").and_then(Value::as_str) == Some("model")
                    && doc.get("has_more").is_some()
                {
                    entry.api_format = Some(ApiFormat::Anthropic);
                }
            }
            Some(entry)
        })
        .collect())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Discovery {
    pub(super) models: Vec<Candidate>,
    truncated: bool,
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum DiscoveryError {
    #[error("上游拒绝了该凭据（401），请重新设置密钥")]
    Unauthorized,
    #[error("{0}")]
    Unavailable(String),
}
impl From<&str> for DiscoveryError {
    fn from(message: &str) -> Self {
        Self::Unavailable(message.into())
    }
}
impl From<String> for DiscoveryError {
    fn from(message: String) -> Self {
        Self::Unavailable(message)
    }
}

pub(crate) async fn discover(
    source: &super::upstreams::Upstream,
    mut headers: axum::http::HeaderMap,
) -> std::result::Result<Discovery, DiscoveryError> {
    use super::upstreams::Auth;
    use axum::http::{HeaderValue, StatusCode};
    let path = match source.auth {
        Auth::Anthropic => {
            headers.insert("anthropic-version", HeaderValue::from_static("2023-06-01"));
            "/v1/models"
        }
        Auth::Google => "/v1beta/models",
        Auth::Bearer => "/v1/models",
    };
    if source.is_preset() {
        headers.insert("x-ai-cove-client", HeaderValue::from_static("turbo"));
    }
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(8))
        .build()
        .map_err(|_| "无法建立模型发现连接")?;
    let response = client
        .get(format!("{}{path}", source.root))
        .headers(headers)
        .send()
        .await
        .map_err(|_| "模型发现请求失败，请检查上游连接")?;
    match response.status() {
        StatusCode::UNAUTHORIZED => return Err(DiscoveryError::Unauthorized),
        StatusCode::FORBIDDEN => {
            return Err("当前凭据无权查看模型列表（403），可手动添加并确认端点".into());
        }
        status if !status.is_success() => {
            return Err(format!(
                "该上游未提供可用的模型列表（{}），可手动添加",
                status.as_u16()
            )
            .into());
        }
        _ => {}
    }
    let bytes = response.bytes().await.map_err(|_| "读取上游模型列表失败")?;
    let doc: Value = serde_json::from_slice(&bytes).map_err(|_| "返回的模型列表格式错误")?;
    let truncated = doc.get("has_more").and_then(Value::as_bool) == Some(true)
        || doc
            .get("nextPageToken")
            .and_then(Value::as_str)
            .is_some_and(|t| !t.is_empty())
        || doc
            .get("next_page_token")
            .and_then(Value::as_str)
            .is_some_and(|t| !t.is_empty());
    Ok(Discovery {
        models: discovered(&source.id, &doc)?,
        truncated,
    })
}

#[test]
fn candidate_migration_recovers_interruption_and_invalid_catalog() -> Result<()> {
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let path = tmp.path().join("candidates.json");
    let file = tmp.path().join("legacy.json");
    fs::write(&file, "{").map_err(|e| e.to_string())?;
    assert!(Catalog::open(&path, &file, "local").is_err());
    assert!(!path.exists());
    fs::remove_file(&file).map_err(|e| e.to_string())?;
    let book = Catalog::open(&path, &file, "local")?;
    assert!(book.models.is_empty());
    let rows: Vec<_> = ["a", "b"]
        .into_iter()
        .map(|s| Candidate::from_entry(s, "same", &Value::Null, "manual"))
        .collect();
    let saved = book.replace(&path, 0, rows)?;
    assert_ne!(
        saved.models.first().map(|v| &v.candidate_id),
        saved.models.last().map(|v| &v.candidate_id)
    );
    Ok(())
}
