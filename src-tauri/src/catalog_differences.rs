use super::{
    CatalogError, CatalogMetadata, OwnershipRecord, catalog_storage, fixed_catalog_path,
    is_fixed_pointer, owned_record,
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
    // No field denotes a model present on only one side. Omitted values differ from JSON null.
    pub(crate) field: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) local: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) codex: Option<Value>,
    pub(crate) kept: bool,
}

impl FieldDifference {
    fn key(&self) -> String {
        self.field.as_ref().map_or_else(
            || {
                if self.local.is_none() {
                    "model:absent".into()
                } else {
                    "model:present".into()
                }
            },
            |key| format!("field:{key}"),
        )
    }
    fn stamp(&self) -> Result<String, CatalogError> {
        let pair = (
            &self.local,
            self.local.is_some(),
            &self.codex,
            self.codex.is_some(),
        );
        Ok(catalog_storage::digest(
            &serde_json::to_vec(&pair).map_err(CatalogError::Json)?,
        ))
    }
}

const CONTEXT_FIELDS: [&str; 2] = ["context_window", "max_context_window"];

type Fields<'a> = BTreeMap<&'a str, &'a Value>;
#[derive(Default)]
struct Pair<'a> {
    local: Option<Fields<'a>>,
    codex: Option<Fields<'a>>,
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

    fn differing_keys(&self, slug: &str) -> Vec<Option<&'a str>> {
        let (Some(local), Some(codex)) = (&self.local, &self.codex) else {
            return vec![None];
        };
        let context = Self::context(local, codex);
        let changed_context = context["max_context_window"]
            .as_u64()
            .is_some_and(|maximum| {
                context["context_window"]
                    .as_u64()
                    .is_some_and(|current| (125_000..=maximum).contains(&current))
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
            .map(Some)
            .collect()
    }
    fn value(side: Option<&Fields<'a>>, key: Option<&str>) -> Option<Value> {
        let side = side?;
        match key {
            Some("supported_reasoning_levels") => {
                let value = *side.get("supported_reasoning_levels")?;
                Some(
                    super::defaults::selected_efforts(value)
                        .map_or_else(|| value.clone(), Value::from),
                )
            }
            Some(k) => side.get(k).map(|v| (*v).clone()),
            None => Some(Value::Object(
                side.iter()
                    .map(|(&k, &v)| (k.to_owned(), v.clone()))
                    .collect(),
            )),
        }
    }
}

fn fields<'a>(iter: impl Iterator<Item = (&'a String, &'a Value)>) -> Fields<'a> {
    iter.filter(|(key, _)| !matches!(key.as_str(), "slug" | "priority"))
        .map(|(k, v)| (k.as_str(), v))
        .collect()
}
fn pairs<'a>(document: &'a Value, record: &'a OwnershipRecord) -> BTreeMap<&'a str, Pair<'a>> {
    let mut pairs = BTreeMap::<_, Pair<'_>>::new();
    for (slug, model) in &record.root_fields {
        pairs.entry(slug.as_str()).or_default().codex = Some(fields(model.iter()));
    }
    for model in document["models"].as_array().into_iter().flatten() {
        if let (Some(slug), Some(obj)) = (model["slug"].as_str(), model.as_object()) {
            pairs.entry(slug).or_default().local = Some(fields(obj.iter()));
        }
    }
    pairs
}
fn has_snapshot(record: &OwnershipRecord, metadata: &CatalogMetadata) -> bool {
    !record.root_fields.is_empty() && metadata.root_source_type.as_deref() == Some("bundled_cli")
}
pub(super) fn counts(
    document: &Value,
    record: &OwnershipRecord,
    metadata: &CatalogMetadata,
) -> BTreeMap<String, usize> {
    if !has_snapshot(record, metadata) {
        return BTreeMap::new();
    }
    pairs(document, record)
        .into_iter()
        .filter_map(|(slug, pair)| {
            let n = pair.differing_keys(slug).len();
            (n > 0).then(|| (slug.to_owned(), n))
        })
        .collect()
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
                let (local, codex) = match (field, &pair.local, &pair.codex) {
                    (Some("context_window"), Some(local), Some(codex)) => (
                        Some(Pair::context(local, local)),
                        Some(Pair::context(local, codex)),
                    ),
                    _ => (
                        Pair::value(pair.local.as_ref(), field),
                        Pair::value(pair.codex.as_ref(), field),
                    ),
                };
                let mut d = FieldDifference {
                    field: field.map(str::to_owned),
                    local,
                    codex,
                    kept: false,
                };
                if let Some(ack) = self
                    .metadata
                    .confirmed_local
                    .get(slug)
                    .and_then(|m| m.get(&d.key()))
                {
                    d.kept = *ack == d.stamp()?;
                }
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
    pub(crate) field: Option<String>,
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
        if !seen.insert((slug, decision.field.as_deref())) {
            return Err(CatalogError::InvalidSchema("同一项只能选择一次。".into()));
        }
        let d = review
            .models
            .get(slug)
            .and_then(|items| items.iter().find(|d| d.field == decision.field))
            .ok_or(CatalogError::ContentChanged)?;
        if decision.choice == DifferenceChoice::Local {
            snapshot
                .metadata
                .confirmed_local
                .entry(slug.into())
                .or_default()
                .insert(d.key(), d.stamp()?);
        } else {
            if !review.root_available {
                return Err(CatalogError::SourceUnavailable);
            }
            adopt_default(entries, slug, d, snapshot.record.root_fields.get(slug))?;
            if let Some(acks) = snapshot.metadata.confirmed_local.get_mut(slug) {
                acks.remove(&d.key());
            }
            if d.field.is_none() && d.codex.is_none() {
                super::remove_catalog_metadata(&mut snapshot.metadata, &[slug.into()]);
            }
            changed.insert(slug.to_owned());
        }
        let fields = d.field.as_deref();
        let keys = if fields == Some("context_window") {
            &CONTEXT_FIELDS[..]
        } else {
            fields.as_slice()
        };
        for &key in keys {
            let keep = decision.choice == DifferenceChoice::Local;
            if !keep
                && d.field.as_deref() == Some("context_window")
                && !snapshot
                    .record
                    .root_fields
                    .get(slug)
                    .is_some_and(|values| values.contains_key(key))
            {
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
    if !changed.is_empty() {
        for model in entries
            .iter()
            .filter(|m| m["slug"].as_str().is_some_and(|s| changed.contains(s)))
        {
            let official_limit = model["slug"]
                .as_str()
                .and_then(|s| snapshot.record.root_fields.get(s))
                .and_then(|m| m.get("auto_compact_token_limit"))
                .and_then(Value::as_u64);
            validate_choices(model, decisions, official_limit)?;
        }
        super::validate_codex_document(&snapshot.document)?;
    }
    let after = if changed.is_empty() {
        None
    } else {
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

fn adopt_default(
    entries: &mut Vec<Value>,
    slug: &str,
    d: &FieldDifference,
    official: Option<&BTreeMap<String, Value>>,
) -> Result<(), CatalogError> {
    let index = entries
        .iter()
        .position(|model| model["slug"].as_str() == Some(slug));
    match (&d.field, &d.codex, index) {
        (Some(field), value, Some(i)) => {
            let model = entries[i]
                .as_object_mut()
                .ok_or(CatalogError::ContentChanged)?;
            let value = if field == "supported_reasoning_levels" {
                official.and_then(|m| m.get(field))
            } else {
                value.as_ref()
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
                model.insert(field.clone(), v.clone());
            } else {
                model.remove(field);
            }
            // A smaller window can invalidate a locally derived compression threshold.
            if field == "context_window"
                && official.is_some_and(|m| !m.contains_key("auto_compact_token_limit"))
                && let Some(context) = model.get(field).and_then(Value::as_u64)
                && let Some(limit) = model.get_mut("auto_compact_token_limit")
                && limit
                    .as_u64()
                    .is_some_and(|n| n > context.saturating_mul(90) / 100)
            {
                *limit = Value::from(context.saturating_mul(90) / 100);
            }
            if field == "supported_reasoning_levels"
                && let Some(levels) = model.get(field).and_then(Value::as_array)
            {
                let mut names = levels.iter().filter_map(super::defaults::effort);
                let default = model.get("default_reasoning_level").and_then(Value::as_str);
                if default.is_some() && !names.clone().any(|e| Some(e) == default) {
                    let fallback = official
                        .and_then(|m| m.get("default_reasoning_level"))
                        .and_then(Value::as_str)
                        .filter(|d| names.clone().any(|e| e == *d))
                        .or_else(|| names.next());
                    if let Some(value) = fallback.map(Value::from) {
                        model.insert("default_reasoning_level".into(), value);
                    }
                }
            }
        }
        (None, None, Some(i)) => {
            entries.remove(i);
        }
        (None, Some(Value::Object(fields)), None) => {
            let mut model = fields.clone();
            model.insert("slug".into(), Value::from(slug));
            let priority = entries
                .iter()
                .filter_map(|model| model["priority"].as_i64())
                .max()
                .unwrap_or(0)
                .saturating_add(1);
            model.insert("priority".into(), Value::from(priority));
            entries.push(Value::Object(model));
        }
        _ => return Err(CatalogError::ContentChanged),
    }
    Ok(())
}

fn validate_choices(
    model: &Value,
    decisions: &[DifferenceDecision],
    official_limit: Option<u64>,
) -> Result<(), CatalogError> {
    let slug = model["slug"].as_str().unwrap_or_default();
    let parsed = catalog_storage::model_from_value(model, slug.to_owned());
    let mut context = false;
    let mut reasoning = false;
    let mut whole = false;
    for d in decisions
        .iter()
        .filter(|d| d.slug == slug && d.choice == DifferenceChoice::Codex)
    {
        match d.field.as_deref() {
            None => whole = true,
            Some("context_window") => context = true,
            Some("supported_reasoning_levels") => reasoning = true,
            _ => {}
        }
    }
    let check = || {
        if whole {
            return parsed.validate_capabilities(false, official_limit);
        }
        if context
            && (parsed.context_window.is_some()
                || parsed.max_context_window.is_some()
                || parsed.auto_compact_token_limit.is_some())
        {
            parsed.validate_context(official_limit)?;
        }
        if reasoning
            && !parsed.supported_reasoning_levels.is_empty()
            && parsed.default_reasoning_level.is_some()
        {
            parsed.validate_reasoning()?;
        }
        Ok(())
    };
    check().map_err(|message| {
        CatalogError::InvalidSchema(format!("{message}。请一起核对相关字段后再保存。"))
    })
}
