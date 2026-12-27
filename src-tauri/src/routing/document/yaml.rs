//! Bind the CC Switch editors to Turbo's per-field journal. Only the provider
//! section participates in edits. A parse error must never expose YAML or keys.
use super::{Deserialize, Result, Serialize, Value, arrays::keyed_entries, json};
use crate::cc_switch::yaml::{
    edit_provider, entries, find_yaml_section_range, has_yaml_reference_tokens, replace_entry,
};
use yaml_serde::Value as Yaml;
const INVALID: &str = "YAML 配置格式不兼容，已保留原文件";
const DSH_PLUGIN: &str = "llm-pi-ai";

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(in crate::routing) enum YamlFile {
    Mcode,
    Omp,
    DshProfile,
    DshCredentials,
    Hermes,
}

impl YamlFile {
    const fn section(self) -> &'static str {
        match self {
            Self::Mcode => "custom_provider",
            Self::Omp => "providers",
            Self::DshProfile => DSH_PLUGIN,
            Self::DshCredentials => "refs",
            Self::Hermes => "custom_providers",
        }
    }
    pub(super) fn parse(self, bytes: Option<&[u8]>) -> Result<Value> {
        let text = std::str::from_utf8(bytes.unwrap_or_default())
            .map_err(|_| INVALID)?
            .trim_start_matches('\u{feff}');
        if text.len() > 4 * 1024 * 1024 {
            return Err("客户端配置过大，请使用仅导出".into());
        }
        if self == Self::DshProfile {
            let mut plugins = serde_json::Map::new();
            for entry in entries(text)? {
                let Some(id) = entry
                    .get("id")
                    .and_then(Yaml::as_str)
                    .filter(|id| matches!(*id, DSH_PLUGIN | "credentials"))
                else {
                    continue;
                };
                if plugins.get(id).is_some() {
                    return Err(format!("DeepSeek Harness 的 {id} 配置重复"));
                }
                let mut plugin = serde_json::to_value(&entry).map_err(|_| INVALID)?;
                plugin.as_object_mut().ok_or(INVALID)?.shift_remove("id");
                plugins.insert(id.into(), plugin);
            }
            return Ok(Value::Object(plugins));
        }
        let native: Yaml = yaml_serde::from_str(text).map_err(|_| INVALID)?;
        if native.is_null() {
            return Ok(json!({}));
        }
        if !native.is_mapping() {
            return Err(INVALID.into());
        }
        if self == Self::DshCredentials && native.get("version").and_then(Yaml::as_u64) != Some(1) {
            return Err("DeepSeek Harness 凭据文件版本无法识别".into());
        }
        let mut result = serde_json::Map::new();
        // These settings are read-only. Model removal must see references even
        // when the provider editor owns only one section of the file.
        if self != Self::DshCredentials {
            for key in [
                "defaultModel",
                "defaultProvider",
                "default_model",
                "model",
                "roles",
                "agents",
                "aliases",
                "fallbacks",
            ] {
                if let Some(value) = native.get(key) {
                    result.insert(
                        key.into(),
                        serde_json::to_value(value).map_err(|_| INVALID)?,
                    );
                }
            }
        }
        let field = self.section();
        if let Some(section) = native.get(field).filter(|v| !v.is_null()) {
            let value = serde_json::to_value(section).map_err(|_| INVALID)?;
            let items = if self == Self::Hermes {
                keyed_entries(value, "name")?
            } else if value.is_object() {
                value
            } else {
                return Err(INVALID.into());
            };
            result.insert(field.into(), items);
        }
        if self == Self::Hermes
            && let Some(dict) = native.get("providers").and_then(Yaml::as_mapping)
        {
            // Dict-only providers are owned by Hermes. Keep only their names for collision checks.
            result.insert(
                "providers".into(),
                Value::Object(
                    dict.keys()
                        .filter_map(Yaml::as_str)
                        .map(|name| (name.into(), Value::Null))
                        .collect(),
                ),
            );
        }
        Ok(Value::Object(result))
    }

    pub(super) fn render(self, pre: Option<&[u8]>, desired: &Value) -> Result<Vec<u8>> {
        let raw = std::str::from_utf8(pre.unwrap_or_default()).map_err(|_| INVALID)?;
        let bom = if raw.starts_with('\u{feff}') {
            "\u{feff}"
        } else {
            ""
        };
        let mut text = raw.trim_start_matches('\u{feff}').to_owned();
        let field = self.section();
        let before = self.parse(pre)?;
        let previous = before.get(field).and_then(Value::as_object);
        let next = desired.get(field).and_then(Value::as_object);
        if self == Self::DshProfile {
            for id in [DSH_PLUGIN, "credentials"] {
                if before.get(id) == desired.get(id) {
                    continue;
                }
                let replacement = desired
                    .get(id)
                    .map(|node| {
                        let mut plugin = json!({"id":id});
                        plugin
                            .as_object_mut()
                            .ok_or(INVALID)?
                            .extend(node.as_object().ok_or(INVALID)?.clone());
                        yaml_serde::to_value(plugin).map_err(|_| INVALID)
                    })
                    .transpose()?;
                text = replace_entry(&text, id, replacement)?;
            }
        } else if self == Self::Hermes || next.is_none() {
            let replacement = next
                .map(|nodes| {
                    let entries = nodes.values().collect::<Vec<_>>();
                    yaml_serde::to_string(&json!({field: entries})).map_err(|_| INVALID)
                })
                .transpose()?
                .unwrap_or_default();
            text = replace_section(text, field, &replacement)?;
        } else if let Some(next) = next {
            if self == Self::DshCredentials && text.trim().is_empty() {
                text = "version: 1\nrecords: {}\n".into();
            }
            if text.trim() == "{}" {
                text.clear();
            }
            let mut count = previous.map_or(0, serde_json::Map::len);
            for key in previous
                .into_iter()
                .flat_map(serde_json::Map::keys)
                .filter(|k| !next.contains_key(*k))
            {
                count -= 1;
                text = edit_provider(&text, field, key, None, None, count == 0)?;
            }
            for (key, val) in next {
                let old = previous.and_then(|m| m.get(key));
                if old != Some(val) {
                    text = edit_provider(&text, field, key, old, Some(val), false)?;
                }
            }
        }
        let preferences = ["defaultModel", "roles"]
            .into_iter()
            .filter(|key| self == Self::Mcode && before.get(*key) != desired.get(*key))
            .collect::<Vec<_>>();
        if !preferences.is_empty() {
            text = crate::cc_switch::yaml::edit_mcode_references(&text, &before, desired)?;
        }
        if raw.contains("\r\n") && !raw.replace("\r\n", "").contains('\n') {
            text = text.replace("\r\n", "\n").replace('\n', "\r\n");
        }
        let output = format!("{bom}{text}").into_bytes();
        if self.parse(Some(&output))? != *desired {
            return Err(INVALID.into());
        }
        if self != Self::DshProfile {
            // Check that patching a section did not change another section (e.g. a YAML alias).
            let rest = |s: &str| -> Result<Yaml> {
                let mut doc: Yaml = yaml_serde::from_str(s).map_err(|_| INVALID)?;
                if doc.is_null() {
                    doc = Yaml::Mapping(yaml_serde::Mapping::default());
                }
                doc.as_mapping_mut()
                    .ok_or(INVALID)?
                    .remove(Yaml::from(field));
                // parse() above has already compared these complete sections.
                for key in &preferences {
                    doc.as_mapping_mut()
                        .ok_or(INVALID)?
                        .remove(Yaml::from(*key));
                }
                Ok(doc)
            };
            if !(self == Self::DshCredentials && raw.trim().is_empty())
                && rest(raw.trim_start_matches('\u{feff}'))? != rest(&text)?
            {
                return Err(INVALID.into());
            }
        }
        Ok(output)
    }
    pub(super) fn empty(self, bytes: &[u8]) -> bool {
        let Ok(text) = std::str::from_utf8(bytes) else {
            return false;
        };
        if text.contains('#') {
            return false;
        }
        if self == Self::DshCredentials {
            return yaml_serde::from_str::<Value>(text)
                .is_ok_and(|v| v == json!({"version":1,"records":{}}));
        }
        matches!(text.trim(), "" | "{}" | "[]")
    }
}

fn replace_section(mut text: String, key: &str, replacement: &str) -> Result<String> {
    if let Some((start, end)) = find_yaml_section_range(&text, key) {
        let old = text.get(start..end).ok_or(INVALID)?;
        if old.lines().any(has_yaml_reference_tokens) {
            return Err(INVALID.into());
        }
        let mut tail = end;
        for line in old.split_inclusive('\n').rev() {
            if !line.trim().is_empty() && !line.trim_start().starts_with('#') {
                break;
            }
            tail -= line.len();
        }
        text.replace_range(start..tail, replacement);
    } else if !replacement.is_empty() {
        if text.trim() == "{}" {
            text.clear();
        }
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(replacement);
    }
    Ok(text)
}
