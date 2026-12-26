//! Adapted from CC Switch `pi_config/mod.rs`:83–168,248–258,473–493, MIT © 2025 Jason Young.
use super::{Document, Result, Selection, Value, api_base, ensure_free, json};

pub(super) fn project(s: &Selection, docs: &mut [Document], base: &str, token: &str) -> Result<()> {
    let [models, settings] = docs else {
        return Err("找不到 Pi 配置文件".into());
    };
    let provider = s.provider_id();
    ensure_free(&models.value, "providers", &provider)?;
    let mut entries = Vec::new();
    for item in &s.models {
        let api = item.api_format.ok_or("缺少接口类型")?;
        let mut model = json!({"id":item.raw_model_id,"name":item.display_name,"api":api.pi(),"baseUrl":api_base(base,api,true)});
        let object = model.as_object_mut().ok_or("Pi 模型格式错误")?;
        if let Some(window) = item.context_window {
            object.insert("contextWindow".into(), json!(window));
        }
        let inputs = item
            .input_modalities
            .iter()
            .filter(|v| matches!(v.as_str(), "image" | "text"))
            .collect::<Vec<_>>();
        if !inputs.is_empty() {
            object.insert("input".into(), json!(inputs));
        }
        if !item.reasoning_levels.is_empty() {
            object.insert("reasoning".into(), json!(true));
        }
        entries.push(model);
    }
    for (key, val) in [
        ("name", json!("Turbo")),
        ("baseUrl", json!(format!("{base}/v1"))),
        ("apiKey", json!(token)),
        ("models", Value::Array(entries)),
    ] {
        models.set(&["providers", &provider, key], val)?;
    }
    let node = models
        .value
        .get("providers")
        .and_then(|v| v.get(&provider))
        .ok_or("缺少 Pi 供应商")?;
    crate::cc_switch::pi::validate_provider_node(&provider, node)?;
    if let Some(id) = &s.default_id {
        settings.set(&["defaultProvider"], json!(provider))?;
        settings.set(&["defaultModel"], json!(s.model(id)?.raw_model_id))?;
    }
    Ok(())
}
