//! CC Switch v4.0.63 live/project/{agy,grok}.rs and `claude_desktop_config.rs`.
//! The gateway is always the selected Turbo binding. No login or account is copied.
use super::{
    Agent, ApiFormat, Document, Result, Selection, Value, ensure_free, external_proxy,
    inventory::DESKTOP_PROFILE, json,
};
use crate::cc_switch::providers::is_claude_safe_model_id;

// CC Switch 4.0.63 agy_config.rs:445–481. An enabled administrator
// gateway takes precedence over a per-user gateway or a Google login.
pub(super) fn admin_gateway_enabled() -> bool {
    if cfg!(test) {
        return false;
    }
    let path = if cfg!(target_os = "macos") {
        std::path::PathBuf::from("/Library/Application Support/Antigravity/admin_settings.json")
    } else if cfg!(windows) {
        std::env::var_os("ProgramData")
            .map_or_else(
                || std::path::PathBuf::from(r"C:\ProgramData"),
                std::path::PathBuf::from,
            )
            .join("Antigravity/admin_settings.json")
    } else {
        std::path::PathBuf::from("/etc/antigravity/admin_settings.json")
    };
    crate::routing::read_json::<Value>(&path)
        .ok()
        .flatten()
        .and_then(|doc| doc.pointer("/gateway/enabled").and_then(Value::as_bool))
        .unwrap_or(false)
}

pub(super) fn agy(s: &Selection, doc: &mut Document, base: &str, token: &str) -> Result<()> {
    if !doc.exporting && admin_gateway_enabled() {
        return Err("Antigravity 正在使用管理员设置的网关，请保留系统配置。".into());
    }
    let chosen = s.model(
        s.default_id
            .as_deref()
            .ok_or("请选择 Antigravity 网关的默认模型")?,
    )?;
    let api = chosen.api_format.ok_or("请设置 API 端点")?;
    if s.models.iter().any(|m| m.api_format != Some(api)) {
        return Err(
            "Antigravity 的网关只能使用一种协议。请统一选择 Chat Completions 或 Gemini Native。"
                .into(),
        );
    }
    if let Some(old) = doc.value.get("gateway") {
        if !old.is_object() {
            return Err("Antigravity 网关格式无效".into());
        }
        if old.get("enabled") != Some(&Value::Bool(false))
            && old
                .get("url")
                .and_then(Value::as_str)
                .is_some_and(external_proxy)
        {
            return Err("Antigravity 已由本地网关管理，请先解除原接入或仅导出".into());
        }
    }
    // Switching the whole gateway avoids forwarding headers from the previous account.
    let wire = api
        .native_value(s.agent)
        .ok_or("Antigravity 网关不支持该协议")?;
    doc.set(
        &["gateway"],
        json!({"enabled":true,"url":base,"apiKey":token,"wireProtocol":wire}),
    )?;
    if api == ApiFormat::GeminiNative && !doc.exporting {
        // CC Switch's genai proxy contract: agy discovers the models via /v1beta/models.
        return doc.remove(&["models"]);
    }
    let list = s.models.iter().map(model_entry).collect::<Vec<_>>();
    doc.set(
        &["models"],
        json!({"defaultModelId":chosen.raw_model_id,"list":list}),
    )
}

fn model_entry(item: &super::Candidate) -> Value {
    let mut entry = serde_json::Map::new();
    entry.insert("modelId".into(), json!(item.raw_model_id));
    entry.insert("displayName".into(), json!(item.display_name));
    if let Some(n) = item.context_window {
        entry.insert("maxTokens".into(), json!(n));
    }
    if !item.reasoning_levels.is_empty() {
        entry.insert("supportsThinking".into(), json!(true));
    }
    if item.api_format == Some(ApiFormat::GeminiNative)
        && item.input_modalities.iter().any(|v| v == "image")
    {
        entry.insert("supportsImages".into(), json!(true));
    }
    Value::Object(entry)
}

impl Selection {
    pub(in crate::routing) fn genai_model_list(&self) -> Vec<Value> {
        let mut entries = self
            .models
            .iter()
            .filter(|m| m.api_format == Some(ApiFormat::GeminiNative))
            .collect::<Vec<_>>();
        // Antigravity discovers its default from the first GenAI entry. Other
        // clients have separate default settings and keep the candidate order.
        if self.agent == Agent::Agy {
            entries.sort_by_key(|model| Some(&model.candidate_id) != self.default_id.as_ref());
        }
        let entries = entries.into_iter().map(model_entry).collect::<Vec<_>>();
        genai_models_of(entries.iter())
    }
}

pub(super) fn grok(s: &Selection, doc: &mut Document, base: &str, token: &str) -> Result<()> {
    let default = s
        .default_id
        .as_ref()
        .ok_or("请选择 Grok Build 的默认模型")?;
    for model in &s.models {
        let id = format!("{}-{}", s.provider_id(), model.raw_model_id);
        ensure_free(&doc.value, "model", &id)?;
        for (key, value) in [
            ("model", json!(model.raw_model_id)),
            ("name", json!(model.display_name)),
            ("base_url", json!(format!("{base}/v1"))),
            ("api_key", json!(token)),
            ("api_backend", json!("responses")),
            (
                "context_window",
                json!(model.context_window.unwrap_or(500_000)),
            ),
        ] {
            doc.set(&["model", &id, key], value)?;
        }
        if &model.candidate_id == default {
            doc.set(&["models", "default"], json!(id))?;
        }
    }
    Ok(())
}

pub(super) fn claude_desktop(
    s: &Selection,
    docs: &mut [Document],
    base: &str,
    token: &str,
) -> Result<()> {
    let [normal, third, profile, meta] = docs else {
        return Err("缺少 Claude Desktop 配置".into());
    };
    if s.models.len() > 200
        || s.models
            .iter()
            .any(|m| !is_claude_safe_model_id(&m.raw_model_id))
    {
        return Err("Claude Desktop 只接受有效的 Claude Sonnet、Opus、Haiku 或 Fable 模型 ID，最多 200 个。".into());
    }
    if !profile
        .value
        .as_object()
        .is_some_and(serde_json::Map::is_empty)
        || meta.value.get("appliedId").and_then(Value::as_str) == Some(DESKTOP_PROFILE)
    {
        return Err("Claude Desktop 中已有同名配置档案，已保留原设置".into());
    }
    normal.set(&["deploymentMode"], json!("3p"))?;
    third.set(&["deploymentMode"], json!("3p"))?;
    let models = s
        .models
        .iter()
        .map(|m| {
            if m.display_name == m.raw_model_id {
                json!(m.raw_model_id)
            } else {
                json!({"name":m.raw_model_id,"labelOverride":m.display_name})
            }
        })
        .collect::<Vec<_>>();
    for (key, value) in [
        ("inferenceGatewayApiKey", json!(token)),
        ("inferenceGatewayAuthScheme", json!("bearer")),
        ("inferenceGatewayBaseUrl", json!(base)),
        ("inferenceProvider", json!("gateway")),
        ("inferenceModels", json!(models)),
        ("disableDeploymentModeChooser", json!(true)),
    ] {
        profile.set(&[key], value)?;
    }
    meta.insert(
        &["entries", DESKTOP_PROFILE],
        json!({"id":DESKTOP_PROFILE,"name":"AI Cove Turbo"}),
    )?;
    meta.set(&["appliedId"], json!(DESKTOP_PROFILE))
}

// CC Switch live/project/agy.rs
fn genai_models_of<'a>(entries: impl Iterator<Item = &'a Value>) -> Vec<Value> {
    entries
        .filter_map(|entry| {
            let id = entry.get("modelId")?.as_str()?;
            let mut model = serde_json::Map::new();
            model.insert("name".into(), json!(format!("models/{id}")));
            model.insert(
                "supportedGenerationMethods".into(),
                json!(["generateContent", "streamGenerateContent", "countTokens"]),
            );
            for (from, to) in [
                ("displayName", "displayName"),
                ("maxTokens", "inputTokenLimit"),
                ("maxOutputTokens", "outputTokenLimit"),
                ("supportsThinking", "thinking"),
            ] {
                if let Some(value) = entry.get(from) {
                    model.insert(to.into(), value.clone());
                }
            }
            Some(Value::Object(model))
        })
        .collect()
}
