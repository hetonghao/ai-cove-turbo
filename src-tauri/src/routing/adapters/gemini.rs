//! CC Switch live/project/gemini.rs:79–137, MIT © 2025 Jason Young.
//! Only update designated variables, never the GOOGLE_* namespace.
use super::{Document, Result, Selection, Value, external_proxy, json};

pub(super) fn project(s: &Selection, docs: &mut [Document], base: &str, token: &str) -> Result<()> {
    let [env, settings] = docs else {
        return Err("缺少 Gemini CLI 配置".into());
    };
    let [model] = s.models.as_slice() else {
        return Err("Gemini CLI 只支持一个默认模型".into());
    };
    if s.default_id.as_ref() != Some(&model.candidate_id) {
        return Err("请明确选择 Gemini CLI 默认模型及 API Key 方式".into());
    }
    if env
        .value
        .get("GOOGLE_GEMINI_BASE_URL")
        .and_then(Value::as_str)
        .is_some_and(external_proxy)
        || env
            .value
            .get("GOOGLE_GENAI_USE_VERTEXAI")
            .is_some_and(|v| v == "true" || v == "1")
        || env.value.get("GOOGLE_API_KEY").is_some()
    {
        return Err("检测到其他 Gemini 认证或本地代理，请先处理配置冲突".into());
    }
    let name = &model.raw_model_id;
    if !name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
    {
        return Err("Gemini 模型 ID 不能安全写入 .env".into());
    }
    env.set(&["GOOGLE_GEMINI_BASE_URL"], json!(base))?;
    env.set(&["GEMINI_API_KEY"], json!(token))?;
    env.set(&["GEMINI_MODEL"], json!(name))?;
    settings.set(
        &["security", "auth", "selectedType"],
        json!("gemini-api-key"),
    )?;
    settings.set(&["model", "name"], json!(name))?;
    Ok(())
}
