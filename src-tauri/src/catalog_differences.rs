use super::{
    CatalogError, CatalogMetadata, OfficialContext, OwnershipRecord, catalog_storage,
    fixed_catalog_path, is_fixed_pointer, owned_record,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CatalogDifferences {
    pub(crate) revision: String,
    pub(crate) root_available: bool,
    pub(crate) models: BTreeMap<String, Vec<FieldDifference>>,
}

#[derive(Debug, Serialize)]
pub(crate) struct FieldDifference {
    // Omitted values differ from JSON null.
    pub(crate) field: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) local: Option<Value>,
    #[serde(rename = "localAfterLimit", skip_serializing_if = "Option::is_none")]
    pub(crate) local_after_limit: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) codex: Option<Value>,
    pub(crate) kept: bool,
}

impl FieldDifference {
    fn key(&self) -> String {
        format!("field:{}", self.field)
    }
    fn matches_ack(&self, acks: Option<&BTreeMap<String, String>>) -> Result<bool, CatalogError> {
        let Some(ack) = acks.and_then(|acks| acks.get(&self.key())) else {
            return Ok(false);
        };
        // A choice saved by an older Turbo must not hide a window that is still over the limit.
        Ok(self.local_after_limit.is_none() && *ack == self.stamp(self.local.as_ref())?)
    }
    fn stamp(&self, local: Option<&Value>) -> Result<String, CatalogError> {
        let pair = (local, local.is_some(), &self.codex, self.codex.is_some());
        Ok(catalog_storage::digest(
            &serde_json::to_vec(&pair).map_err(CatalogError::Json)?,
        ))
    }
}

const CONTEXT_FIELDS: [&str; 2] = ["context_window", "max_context_window"];

type Fields<'a> = BTreeMap<&'a str, &'a Value>;
struct Pair<'a> {
    local: Fields<'a>,
    codex: Fields<'a>,
    limits: OfficialContext,
}
impl<'a> Pair<'a> {
    fn context(local: &Fields<'_>, preferred: &Fields<'_>) -> Value {
        Value::Object(
            CONTEXT_FIELDS
                .into_iter()
                .filter_map(|key| {
                    preferred
                        .get(key)
                        .or_else(|| local.get(key))
                        .map(|&value| (key.to_owned(), value.clone()))
                })
                .collect(),
        )
    }

    fn differing_keys(&self, slug: &str) -> Vec<&'a str> {
        let (local, codex) = (&self.local, &self.codex);
        let context = self.codex_context();
        let changed_context = context["max_context_window"]
            .as_u64()
            .is_some_and(|maximum| {
                context["context_window"]
                    .as_u64()
                    .is_some_and(|current| (self.limits.minimum()..=maximum).contains(&current))
            })
            && context != Self::context(local, local);
        local
            .keys()
            .chain(codex.keys())
            .copied()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .filter(|key| {
                if CONTEXT_FIELDS.contains(key) {
                    return *key == "context_window" && changed_context;
                }
                let (a, b) = (local.get(key).copied(), codex.get(key).copied());
                super::defaults::rule(slug, key, a, b) == super::defaults::Rule::Ask && a != b
            })
            .collect()
    }
    fn codex_context(&self) -> Value {
        let mut context = Self::context(&self.local, &self.codex);
        // If Codex only supplied a ceiling, the fallback local window must also fit it.
        if !self.codex.contains_key("context_window")
            && let Some((window, _)) = self
                .limits
                .capped_windows(context["context_window"].as_u64(), None)
        {
            context["context_window"] = window.into();
        }
        context
    }
    fn difference(&self, field: &str) -> FieldDifference {
        let (local, codex, local_after_limit) = if field == "context_window" {
            let local = Self::context(&self.local, &self.local);
            let codex = self.codex_context();
            let capped = self.limits.capped_windows(
                local["context_window"]
                    .as_u64()
                    .or_else(|| codex["context_window"].as_u64()),
                local["max_context_window"].as_u64(),
            );
            let after = capped.map(|(window, maximum)| {
                serde_json::json!({
                    "context_window": window, "max_context_window": maximum
                })
            });
            (Some(local), Some(codex), after)
        } else {
            (
                Self::value(&self.local, field),
                Self::value(&self.codex, field),
                None,
            )
        };
        FieldDifference {
            field: field.to_owned(),
            local,
            local_after_limit,
            codex,
            kept: false,
        }
    }
    fn value(side: &Fields<'_>, key: &str) -> Option<Value> {
        let value = *side.get(key)?;
        if key == "supported_reasoning_levels" {
            return Some(
                super::defaults::selected_efforts(value).map_or_else(|| value.clone(), Value::from),
            );
        }
        Some(value.clone())
    }
}

fn fields<'a>(iter: impl Iterator<Item = (&'a String, &'a Value)>) -> Fields<'a> {
    iter.filter(|(key, _)| !matches!(key.as_str(), "slug" | "priority"))
        .map(|(k, v)| (k.as_str(), v))
        .collect()
}
fn pairs<'a>(
    document: &'a Value,
    record: &'a OwnershipRecord,
) -> impl Iterator<Item = (&'a str, Pair<'a>)> {
    document["models"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(move |model| {
            let slug = model["slug"].as_str()?;
            let codex = record.root_fields.get(slug)?;
            Some((
                slug,
                Pair {
                    local: fields(model.as_object()?.iter()),
                    codex: fields(codex.iter()),
                    limits: OfficialContext::from_fields(codex),
                },
            ))
        })
}
fn has_snapshot(record: &OwnershipRecord, metadata: &CatalogMetadata) -> bool {
    !record.root_fields.is_empty() && metadata.root_source_type.as_deref() == Some("bundled_cli")
}
pub(super) fn counts(
    document: &Value,
    record: &OwnershipRecord,
    metadata: &CatalogMetadata,
) -> Result<BTreeMap<String, usize>, CatalogError> {
    let mut result = BTreeMap::new();
    if has_snapshot(record, metadata) {
        for (slug, pair) in pairs(document, record) {
            let keys = pair.differing_keys(slug);
            let mut pending = keys.len();
            if let Some(acks) = metadata.confirmed_local.get(slug) {
                for field in keys {
                    if pair.difference(field).matches_ack(Some(acks))? {
                        pending -= 1;
                    }
                }
            }
            if pending > 0 {
                result.insert(slug.to_owned(), pending);
            }
        }
    }
    Ok(result)
}

struct CatalogSnapshot {
    path: PathBuf,
    bytes: Vec<u8>,
    document: Value,
    record: OwnershipRecord,
    metadata: CatalogMetadata,
    metadata_raw: Vec<u8>,
}
impl CatalogSnapshot {
    fn load(home: &Path, config: &Path, recovery: &Path) -> Result<Self, CatalogError> {
        let path = fixed_catalog_path(home);
        let record =
            catalog_storage::read_record(recovery)?.ok_or(CatalogError::SourceUnavailable)?;
        if record.released
            || !owned_record(&record, &path, config)
            || !is_fixed_pointer(
                catalog_storage::read_catalog_pointer(config)?.as_deref(),
                &path,
            )
        {
            return Err(CatalogError::OwnershipConflict);
        }
        let metadata_raw = catalog_storage::read_optional(&catalog_storage::metadata_path(&path))?
            .ok_or(CatalogError::SourceUnavailable)?;
        let metadata = catalog_storage::decode_metadata(&metadata_raw)?;
        if !has_snapshot(&record, &metadata) {
            return Err(CatalogError::SourceUnavailable);
        }
        let bytes = fs::read(&path).map_err(CatalogError::Read)?;
        let document = serde_json::from_slice(&bytes).map_err(CatalogError::Json)?;
        super::validate_codex_document(&document)?;
        Ok(Self {
            path,
            bytes,
            document,
            record,
            metadata,
            metadata_raw,
        })
    }
    fn review(&self) -> Result<CatalogDifferences, CatalogError> {
        let mut models = BTreeMap::new();
        for (slug, pair) in pairs(&self.document, &self.record) {
            let mut diffs = Vec::new();
            for field in pair.differing_keys(slug) {
                let mut d = pair.difference(field);
                d.kept = d.matches_ack(self.metadata.confirmed_local.get(slug))?;
                diffs.push(d);
            }
            if !diffs.is_empty() {
                models.insert(slug.to_owned(), diffs);
            }
        }
        let revision = catalog_storage::digest(
            &serde_json::to_vec(&(
                catalog_storage::digest(&self.bytes),
                self.metadata.root_available,
                &self.metadata.root_source_digest,
                &models,
            ))
            .map_err(CatalogError::Json)?,
        );
        Ok(CatalogDifferences {
            revision,
            root_available: self.metadata.root_available,
            models,
        })
    }
}
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) enum DifferenceChoice {
    Local,
    Codex,
}
#[derive(Debug, Deserialize)]
pub(crate) struct DifferenceDecision {
    pub(crate) slug: String,
    pub(crate) field: String,
    pub(crate) choice: DifferenceChoice,
}

pub(crate) fn catalog_differences(
    home: &Path,
    config: &Path,
    recovery: &Path,
) -> Result<CatalogDifferences, CatalogError> {
    CatalogSnapshot::load(home, config, recovery)?.review()
}

pub(crate) fn prepare_catalog_differences(
    home: &Path,
    config: &Path,
    recovery: &Path,
    expected_revision: &str,
    decisions: &[DifferenceDecision],
) -> Result<PreparedResolution, CatalogError> {
    let mut snapshot = CatalogSnapshot::load(home, config, recovery)?;
    let review = snapshot.review()?;
    if expected_revision != review.revision {
        return Err(CatalogError::ContentChanged);
    }
    if decisions.is_empty() {
        return Err(CatalogError::InvalidSchema("请先选择要保存的字段。".into()));
    }
    let mut seen = BTreeSet::new();
    let mut changed = BTreeSet::new();
    let entries = snapshot.document["models"]
        .as_array_mut()
        .ok_or_else(|| CatalogError::InvalidSchema("缺少 models 数组".into()))?;
    for decision in decisions {
        let slug = decision.slug.as_str();
        if !seen.insert((slug, decision.field.as_str())) {
            return Err(CatalogError::InvalidSchema("同一项只能选择一次。".into()));
        }
        let d = review
            .models
            .get(slug)
            .and_then(|items| items.iter().find(|d| d.field == decision.field))
            .ok_or(CatalogError::ContentChanged)?;
        let keep = decision.choice == DifferenceChoice::Local;
        let official = &snapshot.record.root_fields[slug];
        if !keep && !review.root_available {
            return Err(CatalogError::SourceUnavailable);
        }
        if !keep || d.local_after_limit.is_some() {
            let value = if keep {
                d.local_after_limit.as_ref()
            } else {
                d.codex.as_ref()
            };
            apply_field(entries, slug, &d.field, value, official)?;
            changed.insert(slug.to_owned());
        }
        if keep {
            snapshot
                .metadata
                .confirmed_local
                .entry(slug.into())
                .or_default()
                .insert(
                    d.key(),
                    d.stamp(d.local_after_limit.as_ref().or(d.local.as_ref()))?,
                );
        } else if let Some(acks) = snapshot.metadata.confirmed_local.get_mut(slug) {
            acks.remove(&d.key());
        }
        let field = d.field.as_str();
        let keys = if field == "context_window" {
            &CONTEXT_FIELDS[..]
        } else {
            std::slice::from_ref(&field)
        };
        for &key in keys {
            if !keep && field == "context_window" && !official.contains_key(key) {
                continue;
            }
            super::set_root_field_source(
                &mut snapshot.metadata,
                slug,
                key,
                if keep { "用户" } else { "Codex 默认" },
            );
            super::clear_root_conflict(&mut snapshot.metadata, slug, key);
            if keep {
                super::set_user_override(&mut snapshot.metadata, slug, key);
            } else {
                super::clear_user_override(&mut snapshot.metadata, slug, key);
            }
        }
    }
    snapshot
        .metadata
        .confirmed_local
        .retain(|_, v| !v.is_empty());
    let after = if changed.is_empty() {
        None
    } else {
        super::validate_codex_document(&snapshot.document)?;
        Some(serde_json::to_vec_pretty(&snapshot.document).map_err(CatalogError::Json)?)
    };
    Ok(PreparedResolution {
        snapshot,
        after,
        changed,
    })
}

pub(crate) struct PreparedResolution {
    snapshot: CatalogSnapshot,
    after: Option<Vec<u8>>,
    pub(crate) changed: BTreeSet<String>,
}
impl PreparedResolution {
    pub(crate) fn before_revision(&self) -> String {
        catalog_storage::digest(&self.snapshot.bytes)
    }
    pub(crate) fn after_revision(&self) -> Option<String> {
        self.after.as_deref().map(catalog_storage::digest)
    }
    pub(crate) fn metadata_after(&self) -> &CatalogMetadata {
        &self.snapshot.metadata
    }
    pub(crate) fn check_current(&self, config: &Path, recovery: &Path) -> Result<(), CatalogError> {
        let s = &self.snapshot;
        if !is_fixed_pointer(
            catalog_storage::read_catalog_pointer(config)?.as_deref(),
            &s.path,
        ) {
            return Err(CatalogError::OwnershipConflict);
        }
        let record =
            catalog_storage::read_record(recovery)?.ok_or(CatalogError::SourceUnavailable)?;
        if record.released || !owned_record(&record, &s.path, config) {
            return Err(CatalogError::OwnershipConflict);
        }
        if record.root_fields != s.record.root_fields
            || catalog_storage::read_optional(&catalog_storage::metadata_path(&s.path))?.as_deref()
                != Some(s.metadata_raw.as_slice())
            || fs::read(&s.path).map_err(CatalogError::Read)? != s.bytes
        {
            return Err(CatalogError::ContentChanged);
        }
        Ok(())
    }
    pub(crate) fn write(&self) -> Result<(), CatalogError> {
        if let Some(bytes) = &self.after {
            catalog_storage::write_atomic(&self.snapshot.path, bytes)?;
        }
        catalog_storage::write_metadata(&self.snapshot.path, &self.snapshot.metadata)
    }
}

#[cfg(test)]
pub(crate) fn resolve_catalog_differences(
    home: &Path,
    config: &Path,
    recovery: &Path,
    revision: &str,
    decisions: &[DifferenceDecision],
) -> Result<BTreeSet<String>, CatalogError> {
    let prepared = prepare_catalog_differences(home, config, recovery, revision, decisions)?;
    prepared.check_current(config, recovery)?;
    prepared.write()?;
    Ok(prepared.changed)
}

fn apply_field(
    entries: &mut [Value],
    slug: &str,
    field: &str,
    value: Option<&Value>,
    official: &BTreeMap<String, Value>,
) -> Result<(), CatalogError> {
    let entry = entries
        .iter_mut()
        .find(|model| model["slug"].as_str() == Some(slug))
        .ok_or(CatalogError::ContentChanged)?;
    let model = entry.as_object_mut().ok_or(CatalogError::ContentChanged)?;
    let limits = OfficialContext::from_fields(official);
    let value = if field == "supported_reasoning_levels" {
        official.get(field)
    } else {
        value
    };
    if field == "supported_reasoning_levels"
        && let Some(v) = value.filter(|v| v.is_array())
        && let Some(local) = model.get_mut(field).filter(|v| v.is_array())
    {
        super::defaults::sync_efforts(local, v, true);
    } else if field == "context_window" {
        let context = value
            .and_then(Value::as_object)
            .ok_or(CatalogError::ContentChanged)?;
        model.extend(context.clone());
    } else if let Some(v) = value {
        model.insert(field.to_owned(), v.clone());
    } else {
        model.remove(field);
    }
    // A smaller window can invalidate a locally derived compression threshold.
    if field == "context_window"
        && let Some(context) = model.get(field).and_then(Value::as_u64)
        && let Some(limit) = model.get_mut("auto_compact_token_limit")
        && let Some(number) = limit.as_u64()
    {
        *limit = Value::from(limits.compact_after(number, context));
    }
    if field == "supported_reasoning_levels"
        && let Some(levels) = model.get(field).and_then(Value::as_array)
    {
        let mut names = levels.iter().filter_map(super::defaults::effort);
        let default = model.get("default_reasoning_level").and_then(Value::as_str);
        if default.is_some() && !names.clone().any(|e| Some(e) == default) {
            let fallback = official
                .get("default_reasoning_level")
                .and_then(Value::as_str)
                .filter(|d| names.clone().any(|e| e == *d))
                .or_else(|| names.next());
            if let Some(value) = fallback.map(Value::from) {
                model.insert("default_reasoning_level".into(), value);
            }
        }
    }
    let parsed = catalog_storage::model_from_value(entry, slug.to_owned());
    let check = match field {
        "context_window" => parsed.validate_context(limits),
        "supported_reasoning_levels"
            if !parsed.supported_reasoning_levels.is_empty()
                && parsed.default_reasoning_level.is_some() =>
        {
            parsed.validate_reasoning()
        }
        _ => Ok(()),
    };
    check.map_err(|message| {
        CatalogError::InvalidSchema(format!("{message}。请一起核对相关字段后再保存。"))
    })
}
