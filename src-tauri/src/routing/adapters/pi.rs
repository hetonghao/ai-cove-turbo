//! Adapted from CC Switch `pi_config/mod.rs`:83–168,248–258,473–493, MIT © 2025 Jason Young.
use super::{Document, Result, Selection, Value, api_base, ensure_free, json};

// Pi 1.10 getSupportedThinkingLevels: off disables reasoning, null hides a
// level, and xhigh/max require an explicit mapping.
const LEVELS: [&str; 6] = ["minimal", "low", "medium", "high", "xhigh", "max"];

pub(super) fn reasoning_levels(model: &Value) -> Vec<String> {
    if model.get("reasoning").and_then(Value::as_bool) != Some(true) {
        return vec![];
    }
    let map = model.get("thinkingLevelMap");
    LEVELS
        .into_iter()
        .filter(|&level| {
            map.and_then(|m| m.get(level))
                .map_or(!matches!(level, "xhigh" | "max"), Value::is_string)
        })
        .map(str::to_owned)
        .collect()
}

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
        let supports = |level: &str| item.reasoning_levels.iter().any(|e| e == level);
        if LEVELS.into_iter().any(supports) {
            object.insert("reasoning".into(), json!(true));
            let mut map = serde_json::Map::new();
            for level in LEVELS {
                match (level, supports(level)) {
                    ("xhigh" | "max", true) => {
                        map.insert(level.into(), json!(level));
                    }
                    ("xhigh" | "max", false) | (_, true) => (),
                    (_, false) => {
                        map.insert(level.into(), Value::Null);
                    }
                }
            }
            if !map.is_empty() {
                object.insert("thinkingLevelMap".into(), Value::Object(map));
            }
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
