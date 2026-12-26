//! CC Switch opencode_config.rs:111–155,443–580 · MIT © 2025 Jason Young.
//! Preserve both dialects. Legacy models are grouped by protocol so clients
//! ignoring model-level SDK selection cannot silently use the wrong endpoint.
use super::*;

fn dialect(s: &Selection, doc: &Value) -> Result<bool> {
    let legacy = doc.get("provider");
    let native = doc.get("providers");
    if legacy.is_some_and(|v| !v.is_object()) || native.is_some_and(|v| !v.is_object()) {
        return Err("OpenCode 供应商配置格式有误，已保留原文件".into());
    }
    match s.dialect {
        Dialect::V1 => Ok(false),
        Dialect::V2 => Ok(true),
        Dialect::Auto if legacy.is_some() && native.is_some() => {
            Err("同时存在两套 OpenCode 配置，请选择 V1 或 V2".into())
        }
        Dialect::Auto => Ok(native.is_some() || doc.get("agents").is_some()),
    }
}
fn key(s: &Selection, api: ApiFormat, native: bool) -> String {
    let id = s.provider_id();
    if native {
        return id;
    }
    let suffix = match api {
        ApiFormat::OpenAiChat => "chat",
        ApiFormat::OpenAiResponses => "responses",
        ApiFormat::Anthropic => "messages",
        ApiFormat::GeminiNative => "gemini",
    };
    format!("{id}-{suffix}")
}
pub(super) fn project(s: &Selection, docs: &mut [Document], base: &str, token: &str) -> Result<()> {
    let (global, extra) = docs.split_first_mut().ok_or("缺少 OpenCode 配置")?;
    let native = dialect(s, &global.value)?;
    let (providers, settings, package, agents) = if native {
        ("providers", "settings", "package", "agents")
    } else {
        ("provider", "options", "npm", "agent")
    };
    let mut seen = HashSet::new();
    for item in &s.models {
        let api = item.api_format.ok_or("请先设置 API 端点")?;
        let id = key(s, api, native);
        let uri = api_base(base, api, false);
        if seen.insert(id.clone()) {
            for group in ["provider", "providers"] {
                ensure_free(&global.value, group, &id)?;
            }
            global.set(&[providers, &id, "name"], json!("Turbo"))?;
            global.set(&[providers, &id, package], json!(api.open_code(native)))?;
            global.set(&[providers, &id, settings, "baseURL"], json!(uri))?;
            global.set(&[providers, &id, settings, "apiKey"], json!(token))?;
        }
        let model = &item.raw_model_id;
        global.set(
            &[providers, &id, "models", model, "name"],
            json!(item.display_name),
        )?;
        if native {
            global.set(&[providers, &id, "models", model, "modelID"], json!(model))?;
            global.set(
                &[providers, &id, "models", model, "package"],
                json!(api.open_code(true)),
            )?;
            global.set(
                &[providers, &id, "models", model, "settings", "baseURL"],
                json!(uri),
            )?;
        }
        if let Some(window) = item.context_window
            && native
        {
            global.set(
                &[providers, &id, "models", model, "limit", "context"],
                json!(window),
            )?;
        }
    }
    let model_ref = |id: &str| -> Result<Value> {
        let m = s.model(id)?;
        Ok(json!(format!(
            "{}/{}",
            key(s, m.api_format.ok_or("端点未设置")?, native),
            m.raw_model_id
        )))
    };
    let target = extra.first_mut().unwrap_or(global);
    if let Some(id) = &s.default_id {
        target.set(&["model"], model_ref(id)?)?;
    }
    for (role, id) in &s.roles {
        if !matches!(role.as_str(), "plan" | "build")
            && target.value.get(agents).and_then(|v| v.get(role)).is_none()
        {
            return Err("仅支持已有角色或 Plan、Build".into());
        }
        target.set(&[agents, role, "model"], model_ref(id)?)?;
    }
    Ok(())
}
