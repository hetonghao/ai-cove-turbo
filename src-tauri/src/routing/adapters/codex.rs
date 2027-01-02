//! Profile overrides and declared-auth checks adapted from CC Switch
//! live/project/codex.rs:309–326,1075–1107, MIT © 2025 Jason Young.
use super::{BTreeMap, Document, Result, Selection, Value, ensure_free, external_proxy, json};
use crate::catalog::{CatalogModel, ReasoningLevel, client_model};

// Resumed desktop threads may still select CC Switch's custom provider even
// when a different root provider is active. Never authorize its public marker.
pub(in crate::routing) fn bind_codex_proxy_placeholder(
    cfg: &mut Document,
    base: &str,
    token: &str,
) -> Result<()> {
    let Some((local, _)) = base.split_once("/t/") else {
        return Ok(());
    };
    let Some(custom) = cfg.value.pointer("/model_providers/custom") else {
        return Ok(());
    };
    if custom["base_url"] != format!("{local}/v1")
        || custom["wire_api"] != "responses"
        || custom["experimental_bearer_token"] != crate::routing::CC_SWITCH_PLACEHOLDER
        || custom["requires_openai_auth"] == true
        || custom["enabled"] == false
        || [
            "env_key",
            "api_key",
            "auth",
            "http_headers",
            "env_http_headers",
        ]
        .iter()
        .any(|key| custom.get(key).is_some())
    {
        return Ok(());
    }
    cfg.set(
        &["model_providers", "custom", "base_url"],
        json!(format!("{base}/v1")),
    )?;
    cfg.set(
        &["model_providers", "custom", "experimental_bearer_token"],
        json!(token),
    )
}

fn check_effective_route(doc: &Value, selector: &str, base: &str) -> Result<()> {
    if let Some(profile) = doc.get("profile").and_then(Value::as_str)
        && let Some(settings) = doc.get("profiles").and_then(|p| p.get(profile))
    {
        let overridden = [
            "model_provider",
            "model",
            "openai_base_url",
            "experimental_bearer_token",
            "model_catalog_json",
        ]
        .into_iter()
        .find(
            |key| match (*key, settings.get(key).and_then(Value::as_str)) {
                (_, None) => false,
                ("model_provider", Some(id)) => id != selector,
                _ => true,
            },
        );
        if let Some(key) = overridden {
            return Err(format!("Codex 当前配置档 {profile} 覆盖了 {key}"));
        }
    }
    if doc.get("experimental_bearer_token").is_some() || doc.get("openai_base_url").is_some() {
        return Err("Codex 已有顶层认证或路由覆盖，请先核对".into());
    }
    if let Some(provider) = doc.get("model_provider").and_then(Value::as_str)
        && let Some(url) = doc
            .get("model_providers")
            .and_then(|p| p.get(provider))
            .and_then(|p| p.get("base_url"))
            .and_then(Value::as_str)
        && external_proxy(url)
        && base
            .split_once("/t/")
            .is_none_or(|(local, _)| url != format!("{local}/v1"))
    {
        return Err("Codex 正由其他本地代理管理，请使用仅导出".into());
    }
    ensure_free(doc, "model_providers", selector)
}

pub(super) fn project(s: &Selection, docs: &mut [Document], base: &str, token: &str) -> Result<()> {
    let [cfg, catalog] = docs else {
        return Err("缺少 Codex 配置或目录".into());
    };
    let id = s.provider_id();
    check_effective_route(&cfg.value, &id, base)?;
    bind_codex_proxy_placeholder(cfg, base, token)?;
    match cfg.value.get("model_catalog_json") {
        None => {
            let path = catalog.path.to_str().ok_or("模型目录路径无效")?;
            cfg.set(&["model_catalog_json"], json!(path))?;
        }
        // Rewriting an equivalent path would claim a field owned by the legacy catalog.
        Some(value)
            if value
                .as_str()
                .is_some_and(|p| std::path::Path::new(p) == catalog.path) => {}
        Some(_) => return Err("当前模型目录由外部工具管理，请先核对归属".into()),
    }
    cfg.set(&["model_provider"], json!(id))?;
    for (key, value) in [
        ("name", json!("Turbo")),
        ("base_url", json!(format!("{base}/v1"))),
        ("wire_api", json!("responses")),
        ("experimental_bearer_token", json!(token)),
        ("requires_openai_auth", json!(false)),
        ("supports_websockets", json!(s.websockets)),
    ] {
        cfg.set(&["model_providers", &id, key], value)?;
    }
    if let Some(default) = &s.default_id {
        let model = s.model(default)?;
        cfg.set(&["model"], json!(model.raw_model_id))?;
        if let Some(effort) = &model.reasoning {
            cfg.set(&["model_reasoning_effort"], json!(effort))?;
        }
    } else if cfg
        .value
        .get("model")
        .and_then(Value::as_str)
        .is_some_and(|name| !s.models.iter().any(|m| m.raw_model_id == name))
    {
        return Err("原默认模型不在所选候选中，请明确选择默认模型".into());
    }
    for (role, id) in &s.roles {
        let key: &[&str] = match role.as_str() {
            "review" => &["review_model"],
            "subagent" => &["agents", "default_subagent_model"],
            _ => return Err("未知 Codex 角色".into()),
        };
        cfg.set(key, json!(s.model(id)?.raw_model_id))?;
    }
    if cfg.value.get("model_context_window").is_some()
        && s.catalog_options.iter().any(|o| o.window.is_some())
    {
        return Err("Codex 有全局窗口设置，请先在原目录选择按模型管理上下文".into());
    }
    project_catalog(s, catalog)
}

fn project_catalog(s: &Selection, catalog: &mut Document) -> Result<()> {
    let mut rows = match catalog.value.get("models") {
        Some(v) => v.as_array().cloned().ok_or("无效的 Codex 目录")?,
        None => vec![],
    };
    let positions = s
        .models
        .iter()
        .enumerate()
        .map(|(index, model)| (model.raw_model_id.as_str(), index))
        .collect::<BTreeMap<_, _>>();
    for row in &mut rows {
        let slug = row
            .get("slug")
            .and_then(Value::as_str)
            .ok_or("原有模型缺少 slug")?;
        if !positions.contains_key(slug) && row.get("visibility").is_none_or(|v| v == "list") {
            row["visibility"] = json!("hide");
        }
    }
    for (priority, item) in s.models.iter().enumerate() {
        let pos = rows
            .iter()
            .position(|m| m.get("slug").is_some_and(|v| v == &item.raw_model_id));
        if pos.is_none() {
            let mut model = CatalogModel::basic(item.raw_model_id.clone());
            model.input_modalities = if item.input_modalities.is_empty() {
                vec!["text".into()]
            } else {
                item.input_modalities.clone()
            };
            model.supported_reasoning_levels = item
                .reasoning_levels
                .iter()
                .map(|e| ReasoningLevel {
                    effort: e.clone(),
                    description: String::new(),
                })
                .collect();
            model.default_reasoning_level.clone_from(&item.reasoning);
            model.context_window = item.context_window;
            model.max_context_window = item.context_window;
            rows.push(client_model(model));
        }
        let index = pos.unwrap_or_else(|| rows.len().saturating_sub(1));
        let row = rows.get_mut(index).ok_or("无法定位模型")?;
        let options = s.catalog_options.iter().find(|o| o.id == item.candidate_id);
        row["visibility"] = if options.is_some_and(|o| !o.visible) {
            json!("hide")
        } else {
            json!("list")
        };
        row["priority"] = json!(priority);
        if pos.is_none() || item.source != "codex-existing" {
            row["display_name"] = json!(item.display_name);
        }
        if !item.description.is_empty() {
            row["description"] = json!(item.description);
        }
        if !item.input_modalities.is_empty() {
            row["input_modalities"] = json!(item.input_modalities);
        }
        if !item.reasoning_levels.is_empty() && item.source != "codex-existing" {
            // Keep client-provided descriptions for retained effort levels.
            let previous = row
                .get("supported_reasoning_levels")
                .and_then(Value::as_array);
            let levels = item
                .reasoning_levels
                .iter()
                .map(|effort| {
                    previous
                        .and_then(|items| {
                            items
                                .iter()
                                .find(|v| v.get("effort").is_some_and(|e| e == effort))
                        })
                        .cloned()
                        .unwrap_or_else(|| json!({"effort":effort,"description":""}))
                })
                .collect::<Vec<_>>();
            row["supported_reasoning_levels"] = json!(levels);
            row["default_reasoning_level"] = json!(item.reasoning);
        }
        if let Some(window) = options.and_then(|o| o.window).or(item.context_window) {
            if row
                .get("max_context_window")
                .and_then(Value::as_u64)
                .is_some_and(|max| window > max)
            {
                return Err("超出 Codex 声明的上下文上限".into());
            }
            row["context_window"] = json!(window);
            if let Some(n) = row.get("auto_compact_token_limit").and_then(Value::as_u64) {
                row["auto_compact_token_limit"] = json!(n.min(window.saturating_mul(90) / 100));
            }
        }
    }
    rows.sort_by_key(|row| {
        row.get("slug")
            .and_then(Value::as_str)
            .and_then(|id| positions.get(id))
            .copied()
            .unwrap_or(usize::MAX)
    });
    catalog.set(&["models"], Value::Array(rows))?;
    Ok(())
}
