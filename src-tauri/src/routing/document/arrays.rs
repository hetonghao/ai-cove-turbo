//! `WorkBuddy`, `CodeBuddy`, Copilot and `ZCode` own arrays, but identify their entries
//! by stable keys. Index the entries by those keys while computing an ownership
//! patch so another appending tool or a reordered list cannot change the target.
use super::{Deserialize, Result, Serialize, Value};
use serde_json::Map;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(in crate::routing) enum ArrayFile {
    Copilot,
    Buddy,
    Zcode,
    DesktopMeta,
}

impl ArrayFile {
    const fn arrays(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Self::Copilot => &[("/providers", "name"), ("/models", "provider/id")],
            Self::Buddy => &[("/models", "id"), ("/availableModels", "")],
            Self::Zcode => &[("/config/providerConfigRules/providerRules", "providerId")],
            Self::DesktopMeta => &[("/entries", "id")],
        }
    }
    pub(super) fn index(self, mut native: Value) -> Result<Value> {
        for &(path, key) in self.arrays() {
            if let Some(entries) = native.pointer_mut(path) {
                *entries = keyed_entries(entries.take(), key)?;
            }
        }
        if self == Self::Copilot {
            for (name, provider) in native
                .get("providers")
                .and_then(Value::as_object)
                .into_iter()
                .flatten()
            {
                if name.contains('/')
                    || provider
                        .get("baseUrl")
                        .and_then(Value::as_str)
                        .is_none_or(|v| v.trim().is_empty())
                {
                    return Err("Copilot CLI 供应商缺少有效名称或基址".into());
                }
            }
            for model in native
                .get("models")
                .and_then(Value::as_object)
                .into_iter()
                .flat_map(Map::values)
            {
                let name = model
                    .get("provider")
                    .and_then(Value::as_str)
                    .ok_or("Copilot CLI 模型缺少供应商")?;
                if native.get("providers").and_then(|p| p.get(name)).is_none() {
                    return Err("Copilot CLI 模型引用了不存在的供应商".into());
                }
            }
        }
        Ok(native)
    }
    pub(super) fn native(self, value: &Value) -> Result<Value> {
        let mut output = value.clone();
        for &(path, _) in self.arrays() {
            if let Some(entries) = output.pointer_mut(path) {
                let Value::Object(map) = entries.take() else {
                    return Err("无法安全还原客户端列表".into());
                };
                *entries = Value::Array(map.into_values().collect());
            }
        }
        if self.index(output.clone())? != *value {
            return Err("配置条目标识已变化".into());
        }
        Ok(output)
    }
}

pub(super) fn keyed_entries(value: Value, field: &str) -> Result<Value> {
    let mut map = Map::new();
    let Value::Array(items) = value else {
        return Err("配置应为列表，已保留原文件".into());
    };
    for item in items {
        let get = |name: &str| {
            item.get(name)
                .and_then(Value::as_str)
                .filter(|v| !v.is_empty())
                .ok_or("配置条目缺少标识")
        };
        let key = match field {
            "" => item.as_str().ok_or("可用模型列表格式无效")?.to_owned(),
            "provider/id" => format!("{}/{}", get("provider")?, get("id")?),
            _ => get(field)?.to_owned(),
        };
        if map.insert(key, item).is_some() {
            return Err("配置中存在重复的供应商或模型，未覆盖".into());
        }
    }
    Ok(Value::Object(map))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn order_survives_keyed_edits_and_duplicates_are_rejected() -> Result<()> {
        let value = json!({"models":[{"id":"z","ext":42},{"id":"a"}],"other":true});
        let keyed = ArrayFile::Buddy.index(value.clone())?;
        assert_eq!(ArrayFile::Buddy.native(&keyed)?, value);
        assert!(
            ArrayFile::Buddy
                .index(json!({"models":[{"id":"a"},{"id":"a"}]}))
                .is_err()
        );
        Ok(())
    }
}
