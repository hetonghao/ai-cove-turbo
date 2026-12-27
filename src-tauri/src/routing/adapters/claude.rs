//! CC Switch live/project/claude.rs:35–115, MIT © 2025 Jason Young.
//! Restrict the environment projection to opted-in aliases and local authentication.
use super::{BTreeMap, Document, Result, Selection, Value, external_proxy, json};

pub(super) const ALIASES: [(&str, &str); 5] = [
    ("sonnet", "ANTHROPIC_DEFAULT_SONNET_MODEL"),
    ("haiku", "ANTHROPIC_DEFAULT_HAIKU_MODEL"),
    ("opus", "ANTHROPIC_DEFAULT_OPUS_MODEL"),
    ("fable", "ANTHROPIC_DEFAULT_FABLE_MODEL"),
    ("subagent", "CLAUDE_CODE_SUBAGENT_MODEL"),
];

pub(super) fn project(s: &Selection, docs: &mut [Document], base: &str, token: &str) -> Result<()> {
    let doc = docs.first_mut().ok_or("缺少 Claude Code 配置")?;
    let current = doc.value.get("env");
    if doc.value.get("apiKeyHelper").is_some()
        || current.is_some_and(|env| {
            [
                "ANTHROPIC_API_KEY",
                "CLAUDE_CODE_OAUTH_TOKEN",
                "CLAUDE_CODE_USE_BEDROCK",
                "CLAUDE_CODE_USE_VERTEX",
                "CLAUDE_CODE_USE_FOUNDRY",
                "CLAUDE_CODE_USE_GATEWAY",
                "CLAUDE_CODE_USE_MANTLE",
                "CLAUDE_CODE_USE_ANTHROPIC_AWS",
                "CLAUDE_CODE_USE_ANTHROPIC_GOOGLE_CLOUD",
                "ANTHROPIC_CUSTOM_HEADERS",
            ]
            .iter()
            .any(|k| env.get(k).is_some_and(|v| v != "" && v != "0"))
        })
    {
        return Err("Claude Code 有其他认证来源，请保留外部管理或仅导出".into());
    }
    if current
        .and_then(|e| e.get("ANTHROPIC_BASE_URL"))
        .and_then(Value::as_str)
        .is_some_and(external_proxy)
    {
        return Err("Claude Code 已由本地代理管理，请仅导出".into());
    }
    let mut env = BTreeMap::from([
        ("ANTHROPIC_BASE_URL", json!(base)),
        ("ANTHROPIC_AUTH_TOKEN", json!(token)),
    ]);
    if let Some(id) = &s.default_id {
        let selected = &s.model(id)?.raw_model_id;
        if doc.value.get("model").is_some_and(|m| m != selected) {
            return Err("顶层 model 会覆盖当前选择，请先处理冲突".into());
        }
        env.insert("ANTHROPIC_MODEL", json!(selected));
    }
    for (role, id) in &s.roles {
        let (_, key) = ALIASES
            .iter()
            .find(|(alias, _)| *alias == role)
            .ok_or("Claude Code 不支持该角色")?;
        env.insert(*key, json!(s.model(id)?.raw_model_id));
    }
    let effective = |key: &str| {
        env.get(key)
            .or_else(|| current?.get(key))
            .and_then(Value::as_str)
    };
    let selected = doc
        .value
        .get("model")
        .and_then(Value::as_str)
        .or_else(|| effective("ANTHROPIC_MODEL"));
    let primary = selected.and_then(|model| {
        if let Some((_, key)) = ALIASES
            .iter()
            .find(|(alias, _)| *alias == model && *alias != "subagent")
        {
            effective(key)
        } else {
            Some(model)
        }
    });
    if !s
        .models
        .iter()
        .any(|m| Some(m.raw_model_id.as_str()) == primary)
    {
        return Err("主模型或当前别名没有分配给 Claude Code，请明确选择可用的默认模型".into());
    }
    if s.models.iter().any(|m| {
        Some(m.raw_model_id.as_str()) != primary
            && s.default_id.as_ref() != Some(&m.candidate_id)
            && !s.roles.values().any(|id| id == &m.candidate_id)
    }) {
        return Err("请为所选 Claude 模型指定默认项或别名".into());
    }
    for (key, val) in env {
        doc.set(&["env", key], val)?;
    }
    Ok(())
}
