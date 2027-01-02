//! Only edits explicitly selected paths. Current contents are always the starting point.
mod arrays;
mod yaml;
use super::{
    Agent, Result,
    adapters::Selection,
    digest,
    transaction::{Plan, read_current},
    upstreams::{Vault, random_id},
};
use crate::cc_switch::{
    jsonc_document::JsoncDocument,
    patch::{
        KeyPath, LivePatch,
        dotenv::{self, DotenvPatch},
        json::{self, JsonPatch},
        toml::{self, TomlPatch},
    },
};
pub(super) use arrays::ArrayFile;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};
pub(super) use yaml::YamlFile;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(super) enum Kind {
    Json,
    Jsonc,
    Toml,
    Env,
    Arrays(ArrayFile),
    Yaml(YamlFile),
}
#[derive(Clone, Serialize, Deserialize)]
enum Original {
    Missing,
    Plain(Value),
    Protected(String),
}
#[derive(Clone, Serialize, Deserialize)]
struct OwnedField {
    path: Vec<String>,
    before: Original,
    written: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    model_fields: BTreeMap<String, BTreeMap<String, String>>,
}
impl OwnedField {
    fn previous(&self, vault: &Vault) -> Result<Option<Value>> {
        match &self.before {
            Original::Missing => Ok(None),
            Original::Plain(v) => Ok(Some(v.clone())),
            Original::Protected(id) => serde_json::from_str(&vault.get(id)?)
                .map(Some)
                .map_err(|_| "原凭据不可用".into()),
        }
    }

    fn shared_header(&self, kind: Kind) -> bool {
        if !matches!(self.before, Original::Missing) {
            return false;
        }
        match (kind, self.path.as_slice()) {
            (Kind::Yaml(YamlFile::DshProfile), [key]) => key == "credentials",
            (Kind::Arrays(ArrayFile::Zcode), [key]) => key == "schemaVersion",
            (Kind::Arrays(ArrayFile::Zcode), [root, rules, key]) => {
                root == "config"
                    && rules == "modelConfigRules"
                    && matches!(
                        key.as_str(),
                        "providerModelRules" | "manualProviderModelRules"
                    )
            }
            _ => false,
        }
    }
    // Pi identifies a model by id. Bind individual properties to the model, not
    // the array index, so reordering and user extensions survive a release.
    fn pi_fields(
        key: &[String],
        value: Option<&Value>,
    ) -> BTreeMap<String, BTreeMap<String, String>> {
        if !matches!(key,[group,_,models] if group=="providers" && models=="models") {
            return BTreeMap::new();
        }
        value
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|row| {
                let id = row.get("id")?.as_str()?;
                let fields = row
                    .as_object()?
                    .iter()
                    .filter(|(k, _)| k.as_str() != "id")
                    .map(|(k, v)| (k.clone(), field_hash(Some(v))))
                    .collect();
                Some((id.to_owned(), fields))
            })
            .collect()
    }
    fn release_pi_models(&self, doc: &mut Document) -> Result<()> {
        let Some(value) = at(&doc.value, &self.path) else {
            return Ok(());
        };
        let rows = value
            .as_array()
            .ok_or("Pi 模型列表已被修改，请恢复为数组后重试")?;
        let mut kept = Vec::new();
        for row in rows {
            let Some(mut properties) = row.as_object().cloned() else {
                kept.push(row.clone());
                continue;
            };
            let owned = row
                .get("id")
                .and_then(Value::as_str)
                .and_then(|id| self.model_fields.get(id));
            let original_len = properties.len();
            if let Some(fields) = owned {
                properties.retain(|key, v| {
                    fields
                        .get(key)
                        .is_none_or(|hash| !matches_hash(Some(v), hash))
                });
            }
            // A renamed entry can still contain Turbo's exact per-model address.
            if let Some(address) = properties.get("baseUrl") {
                let hash = field_hash(Some(address));
                if self
                    .model_fields
                    .values()
                    .any(|fields| fields.get("baseUrl") == Some(&hash))
                {
                    properties.remove("baseUrl");
                }
            }
            if owned.is_none() || properties.len() != 1 || properties.len() == original_len {
                kept.push(Value::Object(properties));
            }
        }
        let replacement = (!kept.is_empty()).then_some(Value::Array(kept));
        apply(&mut doc.value, &doc.path, &self.path, replacement)?;
        doc.touched.insert(self.path.clone());
        Ok(())
    }
}
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Ownership {
    pub path: PathBuf,
    pub kind: Kind,
    existed: bool,
    fields: Vec<OwnedField>,
    parents: BTreeSet<Vec<String>>,
}
impl Ownership {
    pub(super) fn matches_disk(&self) -> bool {
        self.fields.is_empty()
            || Document::load(&self.path, self.kind).is_ok_and(|doc| self.matches_document(&doc))
    }

    pub(super) fn matches_document(&self, doc: &Document) -> bool {
        self.fields
            .iter()
            .all(|f| doc.matches_field(&f.path, &f.written))
    }

    pub(super) fn refresh(&mut self, selection: &mut Selection) -> bool {
        self.fields.is_empty()
            || Document::load(&self.path, self.kind).is_ok_and(|doc| {
                self.matches_document(&doc) || self.follow_codex_defaults(&doc, selection)
            })
    }

    // Codex writes its active model and effort back to config.toml. Yield these
    // preferences together without changing the models allowed by the binding.
    pub(super) fn follow_codex_defaults(
        &mut self,
        doc: &Document,
        selection: &mut Selection,
    ) -> bool {
        if self.kind != Kind::Toml || selection.native || selection.agent != Agent::Codex {
            return false;
        }
        let Some(name) = doc.value.get("model").and_then(Value::as_str) else {
            return false;
        };
        let Some(model) = selection.models.iter().find(|m| m.raw_model_id == name) else {
            return false;
        };
        let preference = |field: &OwnedField| matches!(field.path.as_slice(), [key] if key == "model" || key == "model_reasoning_effort");
        let mut changed = false;
        for field in &self.fields {
            if doc.matches_field(&field.path, &field.written) {
                continue;
            }
            if !preference(field) {
                return false;
            }
            if field.path == ["model_reasoning_effort"]
                && !doc
                    .value
                    .get("model_reasoning_effort")
                    .and_then(Value::as_str)
                    .is_some_and(|effort| {
                        model.reasoning_levels.iter().any(|level| level == effort)
                    })
            {
                return false;
            }
            changed = true;
        }
        if changed {
            self.fields.retain(|field| !preference(field));
            selection.default_id = None;
        }
        changed
    }

    // An external manager may have already restored one or both providers.
    // Ignore only entire returned groups. A mixed URL/token pair still fails
    // the normal ownership check, before any file or receipt is committed.
    pub(super) fn skip_returned_codex_fields(
        &mut self,
        doc: &Document,
        vault: &Vault,
    ) -> Result<()> {
        if self.kind != Kind::Toml || doc.kind != self.kind {
            return Ok(());
        }
        let mut returned = BTreeSet::new();
        for field in &self.fields {
            let [root, provider, key] = field.path.as_slice() else {
                return Ok(());
            };
            if root != "model_providers"
                || key != "base_url"
                || doc.matches_field(&field.path, &field.written)
            {
                continue;
            }
            let group = self
                .fields
                .iter()
                .filter(|f| f.path.get(..2) == field.path.get(..2));
            let mut token_returned = false;
            for item in group {
                let current = at(&doc.value, &item.path);
                let before = item.previous(vault)?;
                if item.path == field.path
                    && provider == "custom"
                    && doc.value.get("model_provider").and_then(Value::as_str) != Some("custom")
                    && doc
                        .value
                        .pointer("/model_providers/custom/experimental_bearer_token")
                        .and_then(Value::as_str)
                        == Some(super::CC_SWITCH_PLACEHOLDER)
                    && current
                        .and_then(Value::as_str)
                        .is_some_and(external_loopback)
                {
                    continue;
                }
                if current != before.as_ref() {
                    return Ok(());
                }
                token_returned |= item
                    .path
                    .last()
                    .is_some_and(|k| k == "experimental_bearer_token");
            }
            if token_returned {
                returned.insert(provider.clone());
            }
        }
        self.fields.retain(|f| {
            !f.path
                .get(1)
                .is_some_and(|provider| returned.contains(provider))
        });
        Ok(())
    }
    pub(crate) fn cleanup(&self, vault: &Vault) {
        for id in self.backup_ids() {
            let _ = vault.remove(id);
        }
    }
    pub(super) fn backup_ids(&self) -> impl Iterator<Item = &String> {
        self.fields.iter().filter_map(|f| match &f.before {
            Original::Protected(id) => Some(id),
            _ => None,
        })
    }
    // With several providers, the last one removed may not be the one that
    // created the file. Only inherit missing ancestors and structural defaults.
    pub(super) fn share_structure(&mut self, peer: &Self) {
        if self.kind != peer.kind || self.path != peer.path || self.fields.is_empty() {
            return;
        }
        self.existed &= peer.existed;
        for field in peer.fields.iter().filter(|f| f.shared_header(self.kind)) {
            if !self.fields.iter().any(|f| f.path == field.path) {
                self.fields.push(field.clone());
            }
        }
        for path in &peer.parents {
            if self.fields.iter().any(|f| f.path.starts_with(path)) {
                self.parents.insert(path.clone());
            }
        }
    }
    pub(super) fn resume_keys(&self) -> impl Iterator<Item = &[String]> {
        self.fields
            .iter()
            .filter(|f| !f.shared_header(self.kind))
            .map(|f| f.path.as_slice())
    }
    pub(crate) fn keys(&self) -> impl Iterator<Item = &[String]> {
        self.fields.iter().map(|field| field.path.as_slice())
    }
}

pub(super) struct Document {
    pub path: PathBuf,
    pub(super) exporting: bool,
    kind: Kind,
    bytes: Option<Vec<u8>>,
    existed: bool,
    original: Value,
    pub value: Value,
    touched: BTreeSet<Vec<String>>,
    parents: BTreeSet<Vec<String>>,
    managed: BTreeSet<Vec<String>>,
}

fn field_hash(value: Option<&Value>) -> String {
    let Some(value) = value else {
        return String::new();
    };
    if value.is_object() || value.is_array() {
        // Clients such as agy sort object keys after loading. Preserve the order
        // of arrays and never change the bytes used to detect preview races.
        let mut normalized = value.clone();
        normalized.sort_all_objects();
        return format!("json-{}", digest(normalized.to_string().as_bytes()));
    }
    digest(value.to_string().as_bytes())
}
pub(super) fn matches_hash(value: Option<&Value>, expected: &str) -> bool {
    if expected.starts_with("json-") {
        return field_hash(value) == expected;
    }
    // The original five clients also have receipts with unsorted object digests.
    value.map_or_else(
        || expected.is_empty(),
        |v| digest(v.to_string().as_bytes()) == expected,
    )
}
// A native provider is an atomic entry. An external edit cannot leave half of a
// connection in another profile when the shared credential is removed.
fn external_loopback(raw: &str) -> bool {
    raw.strip_prefix("http://127.0.0.1:")
        .and_then(|s| s.strip_suffix("/v1"))
        .and_then(|port| port.parse::<u16>().ok())
        .is_some_and(|port| port != 0)
}
fn references_local_gateway(node: &Value) -> bool {
    [
        "/apiKey",
        "/api_key",
        "/apiKeyEnv",
        "/options/apiKey",
        "/config/access/apiKey",
    ]
    .iter()
    .filter_map(|key| node.pointer(key)?.as_str())
    .any(|v| v.starts_with(super::LOCAL_PREFIX) || v.starts_with("TURBO_DSH_"))
        || [
            "/url",
            "/baseUrl",
            "/baseURL",
            "/base_url",
            "/options/baseURL",
            "/config/api/baseUrl",
        ]
        .iter()
        .filter_map(|key| node.pointer(key)?.as_str())
        .any(|v| v.starts_with("http://127.0.0.1:") && v.contains("/t/"))
}
fn protected(key: &[String]) -> bool {
    key.last().is_some_and(|k| {
        matches!(
            k.as_str(),
            "apiKey"
                | "api_key"
                | "env_key"
                | "apiKeyEnv"
                | "gateway"
                | "inferenceGatewayApiKey"
                | "inferenceGatewayBaseUrl"
                | "experimental_bearer_token"
                | "ANTHROPIC_AUTH_TOKEN"
                | "ANTHROPIC_API_KEY"
                | "ANTHROPIC_BASE_URL"
                | "GOOGLE_GEMINI_BASE_URL"
                | "GEMINI_API_KEY"
        )
    })
}
fn read_toml(item: &toml_edit::Item) -> Value {
    if let Some(table) = item.as_table_like() {
        return Value::Object(
            table
                .iter()
                .map(|(key, val)| (key.to_owned(), read_toml(val)))
                .collect(),
        );
    }
    if let Some(s) = item.as_str() {
        return json!(s);
    }
    if let Some(b) = item.as_bool() {
        return json!(b);
    }
    if let Some(n) = item.as_integer() {
        return json!(n);
    }
    if let Some(array) = item.as_array()
        && let Some(strings) = array
            .iter()
            .map(toml_edit::Value::as_str)
            .collect::<Option<Vec<_>>>()
    {
        return json!(strings);
    }
    Value::Null
}
fn at<'a>(doc: &'a Value, path: &[String]) -> Option<&'a Value> {
    path.iter().try_fold(doc, |node, k| {
        if let Some(items) = node.as_array() {
            return items
                .iter()
                .find(|row| row.get("id").is_some_and(|id| id == k));
        }
        node.get(k)
    })
}
fn apply(doc: &mut Value, path: &Path, keys: &[String], value: Option<Value>) -> Result<()> {
    // Pi can override baseUrl per model. Identify the element by model ID so
    // reordering models does not redirect or restore a different entry.
    if let [group, provider, models, id, field] = keys
        && group == "providers"
        && models == "models"
        && let Some(rows) = doc
            .get_mut(group)
            .and_then(|v| v.get_mut(provider))
            .and_then(|v| v.get_mut(models))
            .and_then(Value::as_array_mut)
    {
        let mut matches = rows
            .iter_mut()
            .filter(|row| row.get("id").is_some_and(|v| v == id));
        let row = matches.next().ok_or("Pi 模型已移除，请重新检测")?;
        if matches.next().is_some() {
            return Err("Pi 模型 ID 重复，已保留原配置".into());
        }
        return apply(row, path, std::slice::from_ref(field), value);
    }
    let mut edits = JsonPatch::default();
    let key = KeyPath(keys.to_vec());
    if let Some(value) = value {
        edits.set.push((key, value));
    } else {
        edits.remove.push(key);
    }
    edits
        .apply_to(path, doc)
        .map_err(|_| "配置层级不匹配，已保留原文件".to_owned())
}
impl Document {
    // Explicit client edits form the new baseline. A later detach must restore
    // the connection fields only, without resurrecting a removed model.
    pub(super) fn keep_client_edits(&mut self) {
        self.original.clone_from(&self.value);
        self.managed.clear();
        self.parents.clear();
    }
    pub(super) fn owns(&self, key: &[String]) -> bool {
        self.managed.contains(key)
    }
    pub(crate) fn load(path: &Path, kind: Kind) -> Result<Self> {
        let bytes = read_current(path)?;
        Self::parse(path, kind, bytes)
    }
    pub(super) fn use_staged(&mut self, bytes: Option<Vec<u8>>) -> Result<()> {
        *self = Self::parse(&self.path, self.kind, bytes)?;
        Ok(())
    }
    pub(crate) fn blank(path: &Path, kind: Kind) -> Result<Self> {
        let mut doc = Self::parse(path, kind, None)?;
        doc.exporting = true;
        Ok(doc)
    }
    fn parse(path: &Path, kind: Kind, bytes: Option<Vec<u8>>) -> Result<Self> {
        let fail = || format!("无法安全解析 {}，已保留原文件", path.display());
        let current = bytes.as_deref();
        let value = match kind {
            Kind::Json => json::parse(path, current).map_err(|_| fail())?.0,
            Kind::Arrays(layout) => {
                layout.index(json::parse(path, current).map_err(|_| fail())?.0)?
            }
            Kind::Yaml(layout) => layout
                .parse(current)
                .map_err(|e| format!("{}　{e}", path.display()))?,
            Kind::Jsonc => {
                let text = std::str::from_utf8(current.unwrap_or(b"{}\n")).map_err(|_| fail())?;
                let doc = JsoncDocument::parse(text).map_err(|_| fail())?;
                for key in [
                    "provider",
                    "providers",
                    "agents",
                    "agent",
                    "model",
                    "models",
                ] {
                    if doc.root_key_count(key).map_err(|_| fail())? > 1 {
                        return Err(fail());
                    }
                }
                doc.value().clone()
            }
            Kind::Toml => read_toml(toml::parse(path, current).map_err(|_| fail())?.as_item()),
            Kind::Env => {
                let text = std::str::from_utf8(current.unwrap_or_default()).map_err(|_| fail())?;
                Value::Object(
                    dotenv::entries(text)
                        .into_iter()
                        .map(|(k, v)| (k, Value::String(v)))
                        .collect(),
                )
            }
        };
        Ok(Self {
            path: path.to_path_buf(),
            exporting: false,
            kind,
            existed: bytes.is_some(),
            bytes,
            original: value.clone(),
            value,
            touched: BTreeSet::new(),
            parents: BTreeSet::new(),
            managed: BTreeSet::new(),
        })
    }
    pub(super) fn remove(&mut self, path: &[&str]) -> Result<()> {
        let key = KeyPath::new(path).0;
        if at(&self.value, &key).is_some() {
            self.touched.insert(key.clone());
            self.managed.insert(key.clone());
            apply(&mut self.value, &self.path, &key, None)?;
        }
        Ok(())
    }
    pub(in crate::routing) fn insert(&mut self, path: &[&str], value: Value) -> Result<()> {
        if path
            .iter()
            .try_fold(&self.value, |node, key| node.get(*key))
            .is_some()
        {
            return Err("同名供应商或模型已存在，请先处理重复配置或仅导出".into());
        }
        self.set(path, value)
    }
    pub(crate) fn set(&mut self, path: &[&str], value: Value) -> Result<()> {
        if path.is_empty() || path.iter().any(|k| k.is_empty()) {
            return Err("配置路径不能为空".into());
        }
        let key = KeyPath::new(path).0;
        for n in 1..key.len() {
            if let Some(prefix) = key.get(..n)
                && at(&self.value, prefix).is_none()
            {
                self.parents.insert(prefix.to_vec());
            }
        }
        self.touched.insert(key.clone());
        self.managed.insert(key.clone());
        apply(&mut self.value, &self.path, &key, Some(value))
    }
    pub(crate) fn restore(&mut self, owner: &Ownership, vault: &Vault) -> Result<bool> {
        if owner.path != self.path || owner.kind != self.kind {
            return Err("受管配置位置已变更".into());
        }
        // Never restore a former API key under a newly edited host (or vice versa).
        for (base, auth) in [
            ("ANTHROPIC_BASE_URL", "ANTHROPIC_AUTH_TOKEN"),
            ("GOOGLE_GEMINI_BASE_URL", "GEMINI_API_KEY"),
            ("inferenceGatewayBaseUrl", "inferenceGatewayApiKey"),
        ] {
            let find = |name: &str| {
                owner
                    .fields
                    .iter()
                    .find(|f| f.path.last().is_some_and(|k| k == name))
            };
            if let (Some(address), Some(key)) = (find(base), find(auth)) {
                let endpoint_changed = self.fingerprint(&address.path) != address.written;
                let credential_changed = self.fingerprint(&key.path) != key.written;
                if endpoint_changed != credential_changed
                    && (credential_changed || !matches!(key.before, Original::Missing))
                {
                    return Err(format!(
                        "{base} 和 {auth} 只有一项发生了外部修改。请核对这两个字段后重试解除接入。"
                    ));
                }
            }
        }
        let mut conflict = false;
        let mut fields = owner.fields.iter().collect::<Vec<_>>();
        fields.sort_by_key(|f| f.shared_header(self.kind));
        for f in fields {
            if f.shared_header(self.kind) && self.has_remaining_providers() {
                continue;
            }
            if !self.matches_field(&f.path, &f.written) {
                conflict = true;
                if !f.model_fields.is_empty() && matches!(f.before, Original::Missing) {
                    f.release_pi_models(self)?;
                } else if at(&self.value, &f.path).is_some_and(references_local_gateway) {
                    return Err(format!(
                        "{} 的 {} 已在外部修改，仍引用 Turbo 本机通道。请还原此条目，或移除其中的本机地址和令牌引用后重试。",
                        self.path.display(),
                        f.path.join(".")
                    ));
                }
                continue;
            }
            let previous = f.previous(vault)?;
            apply(&mut self.value, &self.path, &f.path, previous)?;
            self.touched.insert(f.path.clone());
        }
        for path in owner.parents.iter().rev() {
            if at(&self.value, path)
                .and_then(Value::as_object)
                .is_some_and(serde_json::Map::is_empty)
            {
                apply(&mut self.value, &self.path, path, None)?;
                self.touched.insert(path.clone());
            }
        }
        self.original = self.value.clone();
        self.existed = owner.existed;
        Ok(conflict)
    }
    fn has_remaining_providers(&self) -> bool {
        match self.kind {
            Kind::Arrays(ArrayFile::Zcode) => self
                .value
                .pointer("/config/providerConfigRules/providerRules")
                .and_then(Value::as_object)
                .is_some_and(|p| !p.is_empty()),
            Kind::Yaml(YamlFile::DshProfile) => self
                .value
                .pointer("/llm-pi-ai/config/providers")
                .and_then(Value::as_object)
                .is_some_and(|p| {
                    p.values().any(|entry| {
                        entry
                            .get("apiKeyEnv")
                            .and_then(Value::as_str)
                            .is_some_and(|v| v.starts_with("TURBO_DSH_"))
                    })
                }),
            _ => false,
        }
    }
    pub(super) fn matches_field(&self, key: &[String], expected: &str) -> bool {
        matches_hash(at(&self.value, key), expected)
    }
    pub(crate) fn revision(&self) -> Option<String> {
        self.bytes.as_deref().map(digest)
    }
    pub(super) fn fingerprint(&self, key: &[String]) -> String {
        field_hash(at(&self.value, key))
    }
    pub(crate) fn changes(&self) -> Vec<String> {
        self.touched
            .iter()
            .filter(|k| {
                !self
                    .touched
                    .iter()
                    .any(|other| other.len() > k.len() && other.starts_with(k))
            })
            .map(|k| k.join("."))
            .collect()
    }
    pub(crate) fn prepare(self, vault: &Vault, commit: bool) -> Result<(Plan, Ownership)> {
        self.prepare_with(|id, value| {
            if commit {
                vault.set(id, &value.to_string())?;
            }
            Ok(())
        })
    }

    pub(super) fn prepare_with(
        self,
        mut backup: impl FnMut(&str, &Value) -> Result<()>,
    ) -> Result<(Plan, Ownership)> {
        let after = if self.touched.is_empty() {
            self.bytes.clone()
        } else {
            let rendered = self.render()?;
            let empty = match self.kind {
                Kind::Env | Kind::Toml => rendered.iter().all(u8::is_ascii_whitespace),
                Kind::Yaml(layout) => layout.empty(&rendered),
                Kind::Json | Kind::Jsonc | Kind::Arrays(_) => {
                    serde_json::from_slice::<Value>(&rendered)
                        .is_ok_and(|v| v.as_object().is_some_and(serde_json::Map::is_empty))
                }
            };
            (self.existed || !empty).then_some(rendered)
        };
        let mut fields = vec![];
        for key in self.managed {
            let previous = at(&self.original, &key);
            let next = at(&self.value, &key);
            if previous == next {
                continue;
            }
            let before = match previous {
                None => Original::Missing,
                Some(v) if protected(&key) => {
                    let id = format!("previous-{}", random_id()?);
                    backup(&id, v)?;
                    Original::Protected(id)
                }
                Some(v) => Original::Plain(v.clone()),
            };
            fields.push(OwnedField {
                model_fields: OwnedField::pi_fields(&key, next),
                path: key,
                before,
                written: field_hash(next),
            });
        }
        let receipt = Ownership {
            path: self.path.clone(),
            kind: self.kind,
            existed: self.existed,
            fields,
            parents: self.parents,
        };
        Ok((Plan::new(self.path, self.bytes, after), receipt))
    }
    pub(crate) fn render(&self) -> Result<Vec<u8>> {
        let fail = || format!("无法保留 {} 原有的设置，已停止写入", self.path.display());
        let pre = self.bytes.as_deref();
        let path = &self.path;
        let bytes = match self.kind {
            Kind::Json | Kind::Arrays(_) => {
                let native;
                let data = if let Kind::Arrays(layout) = self.kind {
                    native = layout.native(&self.value)?;
                    &native
                } else {
                    &self.value
                };
                json::serialize(path, data, &json::parse(path, pre).map_err(|_| fail())?.1)
                    .map_err(|_| fail())?
            }
            Kind::Yaml(layout) => layout
                .render(pre, &self.value)
                .map_err(|e| format!("{}　{e}", path.display()))?,
            Kind::Jsonc => {
                let mut doc = JsoncDocument::parse(
                    std::str::from_utf8(pre.unwrap_or(b"{}\n")).map_err(|_| fail())?,
                )
                .map_err(|_| fail())?;
                doc.apply(&self.value).map_err(|_| fail())?;
                doc.validated_source().map_err(|_| fail())?.into_bytes()
            }
            Kind::Toml => {
                let mut edits = TomlPatch::default();
                for key in &self.touched {
                    let path = KeyPath(key.clone());
                    let v = match at(&self.value, key) {
                        Some(Value::String(s)) => toml_edit::value(s),
                        Some(Value::Bool(b)) => toml_edit::value(*b),
                        Some(Value::Number(n)) => toml_edit::value(n.as_i64().ok_or_else(fail)?),
                        Some(Value::Array(values)) => {
                            let mut array = toml_edit::Array::new();
                            for v in values {
                                array.push(v.as_str().ok_or_else(fail)?);
                            }
                            toml_edit::value(array)
                        }
                        Some(Value::Object(_)) => continue,
                        None => {
                            edits.remove.push(path);
                            continue;
                        }
                        _ => return Err(fail()),
                    };
                    edits.set.push((path, v));
                }
                edits.apply(path, pre).map_err(|_| fail())?
            }
            Kind::Env => {
                let mut edits = DotenvPatch::default();
                for key in &self.touched {
                    let name = key.first().ok_or_else(fail)?.clone();
                    match at(&self.value, key) {
                        Some(Value::String(v)) if !v.contains(['\n', '\r', '\0']) => {
                            edits.set.push((name, v.clone()));
                        }
                        None => edits.remove.push(name),
                        _ => return Err(fail()),
                    }
                }
                edits.apply(path, pre).map_err(|_| fail())?
            }
        };
        let reread = Self::parse(path, self.kind, Some(bytes.clone()))?;
        if self
            .touched
            .iter()
            .any(|p| at(&self.value, p) != at(&reread.value, p))
        {
            return Err(fail());
        }
        Ok(bytes)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exclusive_fields_leave_only_when_unchanged() -> Result<()> {
        let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
        let path = tmp.path().join("settings.json");
        let before =
            br#"{"permissions":{"allow":["read"]},"env":{"ANTHROPIC_AUTH_TOKEN":"former-secret"}}"#;
        std::fs::write(&path, before).map_err(|e| e.to_string())?;
        let vault = Vault::new(tmp.path());
        let mut doc = Document::load(&path, Kind::Json)?;
        doc.set(&["env", "ANTHROPIC_AUTH_TOKEN"], json!("temporary"))?;
        doc.set(&["env", "ANTHROPIC_BASE_URL"], json!("local"))?;
        doc.set(&["env", "CLAUDE_CODE_DISABLE_ARTIFACT"], json!("1"))?;
        let (plan, receipt) = doc.prepare(&vault, true)?;
        let record = serde_json::to_string(&receipt).map_err(|e| e.to_string())?;
        assert!(!record.contains("former-secret") && !record.contains("temporary"));
        let mut changed: Value =
            serde_json::from_slice(&plan.after.ok_or("missing")?).map_err(|e| e.to_string())?;
        changed["env"]["ANTHROPIC_BASE_URL"] = json!("https://other.example");
        std::fs::write(&path, changed.to_string()).map_err(|e| e.to_string())?;
        let mut redirected = Document::load(&path, Kind::Json)?;
        assert!(
            redirected.restore(&receipt, &vault).is_err(),
            "never restore an old key under an externally changed endpoint"
        );
        assert!(!redirected.value.to_string().contains("former-secret"));
        changed["env"]["ANTHROPIC_BASE_URL"] = json!("local");
        changed["env"]["CLAUDE_CODE_DISABLE_ARTIFACT"] = json!("0");
        std::fs::write(&path, changed.to_string()).map_err(|e| e.to_string())?;
        let mut doc = Document::load(&path, Kind::Json)?;
        assert!(doc.restore(&receipt, &vault)?);
        assert_eq!(doc.value["env"]["ANTHROPIC_AUTH_TOKEN"], "former-secret");
        assert_eq!(doc.value["env"]["CLAUDE_CODE_DISABLE_ARTIFACT"], "0");
        assert_eq!(doc.value["permissions"]["allow"], json!(["read"]));
        Ok(())
    }
}
