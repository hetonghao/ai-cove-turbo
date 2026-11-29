use super::{CatalogMetadata, OwnershipRecord, catalog_types::DISCOVERED_DESCRIPTION};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(PartialEq, Eq)]
pub(super) enum Rule {
    Local,
    Codex,
    Ask,
}

fn placeholder(slug: &str, value: &Value) -> bool {
    value.is_null()
        || value.as_str().is_some_and(|text| {
            let text = text.trim();
            text.is_empty()
                || text == DISCOVERED_DESCRIPTION
                || ["Codex model ", "Codex 模型 "]
                    .iter()
                    .any(|prefix| text.strip_prefix(prefix) == Some(slug))
        })
}

pub(super) fn effort(value: &Value) -> Option<&str> {
    value.as_str().or_else(|| value.get("effort")?.as_str())
}

// The editor changes membership with checkboxes; Codex supplies their descriptions.
const EDITABLE_EFFORTS: [&str; 6] = ["low", "medium", "high", "xhigh", "max", "ultra"];

pub(super) fn selected_efforts(value: &Value) -> Option<Vec<&'static str>> {
    let levels = value.as_array()?;
    Some(
        EDITABLE_EFFORTS
            .into_iter()
            .filter(|name| levels.iter().any(|v| effort(v) == Some(*name)))
            .collect(),
    )
}

pub(super) fn rule(slug: &str, key: &str, local: Option<&Value>, codex: Option<&Value>) -> Rule {
    if matches!(key, "slug" | "priority" | "default_reasoning_level") {
        return Rule::Local;
    }
    if let Some(value) = local.filter(|v| !v.is_null()) {
        match key {
            // There is one visibility toggle in Turbo; both Codex spellings mean hidden.
            "visibility"
                if matches!(value.as_str(), Some("hide" | "none"))
                    && matches!(codex.and_then(Value::as_str), Some("hide" | "none")) =>
            {
                return Rule::Codex;
            }
            "display_name" | "visibility" | "context_window" | "max_context_window" => {
                return Rule::Ask;
            }
            "description" if !placeholder(slug, value) => return Rule::Ask,
            "supported_reasoning_levels"
                if selected_efforts(value) != codex.and_then(selected_efforts) =>
            {
                return Rule::Ask;
            }
            _ => {}
        }
    }
    if codex.is_some() {
        Rule::Codex
    } else {
        Rule::Local
    }
}

// Update the read-only part even when the editable sets still need a decision.
pub(super) fn sync_efforts(local: &mut Value, codex: &Value, adopt_selection: bool) -> bool {
    let (Some(local), Some(codex)) = (local.as_array_mut(), codex.as_array()) else {
        return false;
    };
    let previous_len = local.len();
    if adopt_selection {
        local.retain(|v| {
            !effort(v).is_some_and(|name| {
                EDITABLE_EFFORTS.contains(&name) && !codex.iter().any(|o| effort(o) == Some(name))
            })
        });
    }
    let mut changed = local.len() != previous_len;
    for official in codex {
        let Some(name) = effort(official) else {
            continue;
        };
        if let Some(existing) = local.iter_mut().find(|v| effort(v) == Some(name)) {
            if let Some(details) = official.as_object() {
                if let Some(obj) = existing.as_object_mut() {
                    for (key, value) in details {
                        if obj.get(key) != Some(value) {
                            obj.insert(key.clone(), value.clone());
                            changed = true;
                        }
                    }
                } else {
                    existing.clone_from(official);
                    changed = true;
                }
            }
        } else if adopt_selection || !EDITABLE_EFFORTS.contains(&name) {
            local.push(official.clone());
            changed = true;
        }
    }
    changed
}

pub(super) fn reconcile(
    document: &mut Value,
    official: &BTreeMap<String, BTreeMap<String, Value>>,
    previous: &OwnershipRecord,
    metadata: &mut CatalogMetadata,
) -> bool {
    let mut changed = false;
    for entry in document
        .get_mut("models")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
    {
        let Some(model) = entry.as_object_mut() else {
            continue;
        };
        let Some(slug) = model.get("slug").and_then(Value::as_str).map(str::to_owned) else {
            continue;
        };
        let Some(fields) = official.get(&slug) else {
            continue;
        };
        for (key, value) in fields {
            let local = model.get(key);
            if local == Some(value) {
                continue;
            }
            let action = rule(&slug, key, local, Some(value));
            if key == "supported_reasoning_levels"
                && value.is_array()
                && local.is_some_and(Value::is_array)
            {
                if let Some(levels) = model.get_mut(key) {
                    changed |= sync_efforts(levels, value, false);
                }
                continue;
            }
            // An adopted description follows Codex until the user edits the actual text.
            let following_description = key == "description"
                && metadata
                    .field_sources
                    .get(&slug)
                    .and_then(|m| m.get(key))
                    .is_some_and(|s| s == "Codex 默认")
                && previous.root_fields.get(&slug).and_then(|m| m.get(key)) == local;
            if action == Rule::Codex || following_description {
                model.insert(key.clone(), value.clone());
                super::set_root_field_source(metadata, &slug, key, "Codex 默认");
                super::clear_root_conflict(metadata, &slug, key);
                super::clear_user_override(metadata, &slug, key);
                if let Some(acks) = metadata.confirmed_local.get_mut(&slug) {
                    acks.remove(&format!("field:{key}"));
                }
                changed = true;
            }
        }
    }
    metadata.confirmed_local.retain(|_, keys| !keys.is_empty());
    changed
}
