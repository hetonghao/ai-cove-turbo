//! Only edit entries associated with a recognized URL. The UI supplies a model
//! ID, never a file, provider name, index or arbitrary document path.
use super::{Agent, Document, Inspection, Result, Route, Value, entries, model_entries, text};
use crate::routing::adapters::Selection;

const REFERENCED: &str = "默认模型或角色仍在使用这个模型。请先在客户端更换引用，再重新检测。";
const CHANGED: &str = "模型或配置来源已变化，请重新检测后再移除。";

fn references(root: &Value, provider: &str, model: &str) -> bool {
    fn walk(value: &Value, matches: &impl Fn(&str) -> bool, in_role: bool, provider: &str) -> bool {
        match value {
            Value::Object(map) => map.iter().any(|(key, child)| {
                let k = key.to_ascii_lowercase();
                match k.as_str() {
                    "provider"
                    | "providers"
                    | "custom_provider"
                    | "custom_providers"
                    | "models"
                    | "inferencemodels"
                    | "modelconfigrules"
                    | "providerconfigrules" => false,
                    "defaultmodel"
                        if value
                            .get("defaultProvider")
                            .and_then(Value::as_str)
                            .is_some_and(|p| p != provider) =>
                    {
                        false
                    }
                    "roles" | "aliases" | "fallbacks" | "primary" | "default" => {
                        walk(child, matches, true, provider)
                    }
                    "model" if child.is_object() => {
                        ["name", "id", "primary", "fallbacks", "default"]
                            .iter()
                            .any(|field| {
                                child
                                    .get(field)
                                    .is_some_and(|v| walk(v, matches, true, provider))
                            })
                    }
                    _ => walk(child, matches, in_role || k.contains("model"), provider),
                }
            }),
            Value::Array(items) => items.iter().any(|v| walk(v, matches, in_role, provider)),
            Value::String(s) => in_role && matches(s),
            _ => false,
        }
    }
    let qualified = format!("{provider}/{model}");
    let matches = |s: &str| {
        let value = s.trim().trim_start_matches("custom_provider:");
        value == model || value == qualified
    };
    // A Codex profile can override a role inherited from a different root
    // provider. Keep checking every other field and every other profile.
    let mut effective;
    let root = if let Some(profile) =
        text(root, &["/profile"]).and_then(|name| root.get("profiles")?.get(name))
        && text(profile, &["/model_provider"]) == Some(provider)
        && let Some(other) = text(root, &["/model_provider"]).filter(|id| *id != provider)
        && let Some(url) = root
            .get("model_providers")
            .and_then(|p| p.get(other))
            .and_then(|p| text(p, &["/base_url"]))
        && url.starts_with("https://")
        && !super::is_cove_address(url)
    {
        effective = root.clone();
        for path in ["/model", "/review_model", "/agents/default_subagent_model"] {
            if profile.pointer(path).is_some_and(Value::is_string)
                && let Some(value) = effective.pointer_mut(path)
            {
                *value = Value::Null;
            }
        }
        &effective
    } else {
        root
    };
    walk(root, &matches, false, provider)
        || text(root, &["/models/defaultModelId"]).is_some_and(matches)
}

impl Selection {
    pub(in crate::routing) fn guard_model_removal(
        &self,
        docs: &[Document],
        model: &str,
    ) -> Result<()> {
        let item = self
            .models
            .iter()
            .find(|m| m.raw_model_id == model)
            .ok_or(CHANGED)?;
        let id = &item.candidate_id;
        if self.default_id.as_ref() == Some(id) || self.roles.values().any(|role| role == id) {
            return Err("默认模型或角色仍在使用这个模型。请先在「调整分配」中更换引用。".into());
        }
        let base = self.provider_id();
        let group = item.api_format.map(|api| self.protocol_provider_id(api));
        if docs.iter().any(|d| {
            references(&d.value, &base, model)
                || group
                    .as_ref()
                    .is_some_and(|id| references(&d.value, id, model))
        }) {
            return Err(REFERENCED.into());
        }
        Ok(())
    }
}

impl Inspection {
    pub(in crate::routing) fn guard_client_references(
        &self,
        docs: &[Document],
        model: &str,
    ) -> Result<()> {
        if self.providers.iter().any(|p| {
            p.route.is_some()
                && p.models.iter().any(|id| id == model)
                && docs.iter().any(|doc| references(&doc.value, &p.id, model))
        }) {
            return Err(REFERENCED.into());
        }
        Ok(())
    }
    pub(in crate::routing) fn remove_client_model(
        &self,
        app: Agent,
        docs: &mut [Document],
        model: &str,
    ) -> Result<usize> {
        if self.default_model.as_deref() == Some(model)
            || matches!(app, Agent::Claude | Agent::Gemini)
        {
            return Err(REFERENCED.into());
        }
        self.guard_client_references(docs, model)?;
        let mut count = 0;
        for provider in self
            .providers
            .iter()
            .filter(|p| p.route.is_some() && p.models.iter().any(|name| name == model))
        {
            for (file, path) in &provider.locations {
                if app == Agent::Codex {
                    let catalog = docs
                        .iter_mut()
                        .find(|d| d.path.ends_with("model-catalogs/ai_cove_turbo.json"))
                        .ok_or(CHANGED)?;
                    // Keep Codex metadata and built-in definitions. Hidden entries
                    // are excluded from both its picker and native inspection.
                    let mut rows = catalog
                        .value
                        .get("models")
                        .and_then(Value::as_array)
                        .cloned()
                        .ok_or(CHANGED)?;
                    let row = rows
                        .iter_mut()
                        .find(|row| row["slug"] == model)
                        .ok_or(CHANGED)?;
                    row["visibility"] = Value::from("hide");
                    catalog.set(&["models"], Value::Array(rows))?;
                } else {
                    if app == Agent::Agy && self.official_login {
                        return Err("Antigravity 原生直连时由客户端管理模型。".into());
                    }
                    let doc = docs.iter_mut().find(|d| d.path == *file).ok_or(CHANGED)?;
                    let prefix = path.iter().map(String::as_str).collect::<Vec<_>>();
                    remove_entry(app, doc, &prefix, &provider.id, model)?;
                }
                count += 1;
            }
        }
        if count == 0 {
            return Err(CHANGED.into());
        }
        Ok(count)
    }
    pub(in crate::routing) fn managed_gateway(&self) -> bool {
        self.providers.iter().any(|p| p.route == Some(Route::Turbo))
    }
}

fn remove_entry(
    app: Agent,
    doc: &mut Document,
    prefix: &[&str],
    provider: &str,
    model: &str,
) -> Result<()> {
    match app {
        Agent::WorkBuddy | Agent::Codebuddy => {
            doc.remove(&["models", model])?;
            doc.remove(&["availableModels", model])
        }
        Agent::Kimi | Agent::Copilot => {
            let keys = entries(&doc.value, "/models")
                .filter(|(_, row)| {
                    text(row, &["/provider"]) == Some(provider)
                        && text(row, &["/model", "/id"]) == Some(model)
                })
                .map(|(key, _)| key.clone())
                .collect::<Vec<_>>();
            for key in keys {
                if text(&doc.value, &["/default_model", "/model"]) == Some(&key) {
                    return Err(REFERENCED.into());
                }
                doc.remove(&["models", &key])?;
            }
            Ok(())
        }
        Agent::GrokBuild => {
            if text(&doc.value, &["/models/default"]) == Some(provider) {
                return Err(REFERENCED.into());
            }
            doc.remove(prefix)
        }
        Agent::ZCode => {
            let mut path = prefix.to_vec();
            path.extend(["config", "personalModelIds"]);
            remove_from_list(doc, &path, model)?;
            path.pop();
            path.push("modelOrder");
            if node(&doc.value, &path).is_some_and(|v| {
                model_entries(Some(v))
                    .iter()
                    .any(|(name, _)| *name == model)
            }) {
                remove_from_list(doc, &path, model)?;
            }
            Ok(())
        }
        Agent::ClaudeDesktop => remove_from_list(doc, &["inferenceModels"], model),
        Agent::Agy => remove_from_list(doc, &["models", "list"], model),
        _ => {
            // A model-level override can be the only AI Cove URL in an otherwise
            // unrelated Pi / OpenCode provider. Its prefix already ends in the ID.
            let prefix = match prefix {
                [group, _, "models", _] if matches!(*group, "providers" | "provider") => {
                    prefix.get(..2).ok_or(CHANGED)?
                }
                _ => prefix,
            };
            let provider_node = node(&doc.value, prefix).ok_or(CHANGED)?;
            if text(
                provider_node,
                &["/model", "/defaultModel", "/default_model"],
            ) == Some(model)
            {
                return Err(REFERENCED.into());
            }
            let mut path = prefix.to_vec();
            path.push(if provider_node.get("models").is_some() {
                "models"
            } else {
                "model"
            });
            remove_from_list(doc, &path, model)?;
            if app == Agent::OpenClaw {
                let key = format!("{provider}/{model}");
                doc.remove(&["agents", "defaults", "models", &key])?;
            }
            Ok(())
        }
    }
}

fn node<'a>(root: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    keys.iter().try_fold(root, |v, key| v.get(*key))
}

fn remove_from_list(doc: &mut Document, path: &[&str], model: &str) -> Result<()> {
    let value = node(&doc.value, path).ok_or(CHANGED)?;
    if value.is_object() {
        let mut key = path.to_vec();
        key.push(model);
        return doc.remove(&key);
    }
    let mut kept = value.as_array().cloned().ok_or(REFERENCED)?;
    let size = kept.len();
    kept.retain(|v| {
        v.as_str()
            .or_else(|| text(v, &["/id", "/modelId", "/model", "/name"]))
            != Some(model)
    });
    if kept.len() + 1 != size {
        return Err("模型 ID 不唯一或已变化，请在客户端核对后重新检测。".into());
    }
    doc.set(path, Value::Array(kept))
}
