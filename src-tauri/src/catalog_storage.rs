use std::{
    collections::{BTreeMap, HashSet},
    fs,
    io::Write,
    path::{Path, PathBuf},
};

use serde_json::{Value, json};
use tempfile::NamedTempFile;
use toml_edit::{DocumentMut, value};

use super::catalog_diff::{diff_models, models_document};
use super::catalog_types::OwnershipRecord;
use super::{
    CatalogError, CatalogMetadata, CatalogModel, CatalogStatus, ReasoningLevel, ServiceTier,
};

pub(super) fn status_from_file(
    fixed_path: &Path,
    record: &OwnershipRecord,
    restart_required: bool,
    loaded: bool,
    request_verified: bool,
) -> Result<CatalogStatus, CatalogError> {
    let bytes = fs::read(fixed_path).map_err(CatalogError::Read)?;
    let document: Value = serde_json::from_slice(&bytes).map_err(CatalogError::Json)?;
    let metadata = read_metadata(fixed_path);
    let models = models_with_metadata(&bytes, &metadata)?;
    let baseline = if record.baseline_document.is_null() {
        models_document(&record.baseline_models)
    } else {
        record.baseline_document.clone()
    };
    Ok(CatalogStatus {
        path: fixed_path.display().to_string(),
        state: "owned".to_owned(),
        source_path: record
            .source_path
            .as_ref()
            .map(|path| path.display().to_string()),
        models,
        changes: diff_models(&baseline, &document),
        difference_counts: super::differences::counts(&document, record, &metadata)?,
        context: super::context::status(record)?,
        codex_context_limits: record
            .root_fields
            .iter()
            .filter(|_| metadata.root_source_type.as_deref() == Some("bundled_cli"))
            .filter_map(|(slug, fields)| {
                Some((
                    slug.clone(),
                    super::OfficialContext::from_fields(fields).maximum?,
                ))
            })
            .collect(),
        restart_required,
        loaded,
        request_verified,
        revision: digest(&bytes),
        problem: None,
        metadata,
    })
}

pub(super) fn models_with_metadata(
    bytes: &[u8],
    metadata: &CatalogMetadata,
) -> Result<Vec<CatalogModel>, CatalogError> {
    let root_slugs = root_slugs(metadata);
    Ok(parse_models(bytes)?
        .into_iter()
        .map(|mut model| {
            model.root_presence = root_slugs
                .as_ref()
                .is_some_and(|slugs| slugs.contains(&model.slug));
            model.root_missing = root_slugs.as_ref().is_some_and(|slugs| {
                !slugs.contains(&model.slug)
                    && metadata
                        .root_removed_slugs
                        .iter()
                        .any(|slug| slug == &model.slug)
            });
            if let Some(sources) = metadata.field_sources.get(&model.slug) {
                model.field_sources.clone_from(sources);
            }
            if let Some(conflicts) = metadata.conflicts.get(&model.slug) {
                model.conflicts.clone_from(conflicts);
            }
            model
        })
        .collect())
}

fn root_slugs(metadata: &CatalogMetadata) -> Option<HashSet<String>> {
    (metadata.root_available && metadata.root_source_type.as_deref() == Some("bundled_cli"))
        .then(|| metadata.root_seen_slugs.iter().cloned().collect())
}

pub(super) fn parse_models(bytes: &[u8]) -> Result<Vec<CatalogModel>, CatalogError> {
    let document: Value = serde_json::from_slice(bytes).map_err(CatalogError::Json)?;
    let models = document
        .get("models")
        .and_then(Value::as_array)
        .ok_or_else(|| CatalogError::InvalidSchema("缺少 models 数组".to_owned()))?;
    let mut result = Vec::with_capacity(models.len());
    let mut seen = std::collections::HashSet::new();
    for model in models {
        let slug = model
            .get("slug")
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| CatalogError::InvalidSchema("模型缺少 slug".to_owned()))?
            .to_owned();
        if !seen.insert(slug.clone()) {
            return Err(CatalogError::InvalidSchema(format!(
                "模型 slug 重复：{slug}"
            )));
        }
        result.push(model_from_value(model, slug));
    }
    Ok(result)
}

pub(super) fn valid_truncation_policy(entry: &Value) -> bool {
    entry.get("truncation_policy").is_some_and(|policy| {
        matches!(
            policy.get("mode").and_then(Value::as_str),
            Some("tokens" | "bytes")
        ) && policy
            .get("limit")
            .and_then(Value::as_u64)
            .is_some_and(|limit| limit > 0)
    })
}

pub(super) fn model_from_value(model: &Value, slug: String) -> CatalogModel {
    CatalogModel {
        display_name: string_field(model, "display_name"),
        description: string_field(model, "description"),
        visibility: string_field_or(model, "visibility", "list"),
        priority: model
            .get("priority")
            .and_then(Value::as_i64)
            .unwrap_or_default(),
        context_window: number_field(model, "context_window"),
        max_context_window: number_field(model, "max_context_window"),
        effective_context_window_percent: model
            .get("effective_context_window_percent")
            .and_then(Value::as_u64)
            .and_then(|value| u8::try_from(value).ok()),
        auto_compact_token_limit: number_field(model, "auto_compact_token_limit"),
        truncation_policy: model.get("truncation_policy").cloned(),
        shell_type: string_field_or(model, "shell_type", "shell_command"),
        support_verbosity: bool_field_or(model, "support_verbosity", true),
        input_modalities: string_array(model, "input_modalities"),
        supported_reasoning_levels: reasoning_levels(model),
        default_reasoning_level: optional_string(model, "default_reasoning_level"),
        supports_reasoning_summary_parameter: bool_field(
            model,
            "supports_reasoning_summary_parameter",
        ),
        default_reasoning_summary: optional_string(model, "default_reasoning_summary"),
        service_tiers: service_tiers(model),
        default_service_tier: optional_string(model, "default_service_tier"),
        use_responses_lite: bool_field(model, "use_responses_lite"),
        prefer_websockets: bool_field(model, "prefer_websockets"),
        supports_image_detail_original: bool_field(model, "supports_image_detail_original"),
        supports_search_tool: bool_field(model, "supports_search_tool"),
        supports_parallel_tool_calls: bool_field(model, "supports_parallel_tool_calls"),
        tool_mode: optional_string(model, "tool_mode"),
        experimental_supported_tools: string_array(model, "experimental_supported_tools"),
        base_instructions: optional_string(model, "base_instructions"),
        minimal_client_version: optional_string(model, "minimal_client_version"),
        supported_in_api: model
            .get("supported_in_api")
            .and_then(Value::as_bool)
            .unwrap_or(true),
        root_presence: false,
        root_missing: true,
        field_sources: BTreeMap::default(),
        conflicts: Vec::new(),
        slug,
    }
}

fn number_field(model: &Value, key: &str) -> Option<u64> {
    model
        .get(key)
        .and_then(Value::as_u64)
        .filter(|value| *value > 0)
}

fn optional_string(model: &Value, key: &str) -> Option<String> {
    model.get(key).and_then(Value::as_str).map(str::to_owned)
}

fn bool_field(model: &Value, key: &str) -> bool {
    model.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn bool_field_or(model: &Value, key: &str, fallback: bool) -> bool {
    model.get(key).and_then(Value::as_bool).unwrap_or(fallback)
}

fn string_array(model: &Value, key: &str) -> Vec<String> {
    model
        .get(key)
        .and_then(Value::as_array)
        .map(|values| {
            values
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn reasoning_levels(model: &Value) -> Vec<ReasoningLevel> {
    model
        .get("supported_reasoning_levels")
        .and_then(Value::as_array)
        .map(|values| {
            values
                .iter()
                .filter_map(|value| {
                    value
                        .as_str()
                        .map(|effort| ReasoningLevel {
                            effort: effort.to_owned(),
                            description: String::new(),
                        })
                        .or_else(|| {
                            Some(ReasoningLevel {
                                effort: value.get("effort")?.as_str()?.to_owned(),
                                description: value
                                    .get("description")
                                    .and_then(Value::as_str)
                                    .unwrap_or_default()
                                    .to_owned(),
                            })
                        })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn service_tiers(model: &Value) -> Vec<ServiceTier> {
    model
        .get("service_tiers")
        .and_then(Value::as_array)
        .map(|values| {
            values
                .iter()
                .filter_map(|value| {
                    Some(ServiceTier {
                        id: value.get("id")?.as_str()?.to_owned(),
                        name: value
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned(),
                        description: value
                            .get("description")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

pub(super) fn metadata_path(fixed_path: &Path) -> PathBuf {
    fixed_path.with_file_name("ai_cove_turbo.metadata.json")
}

pub(super) fn read_metadata(fixed_path: &Path) -> CatalogMetadata {
    let path = metadata_path(fixed_path);
    let Ok(bytes) = fs::read(&path) else {
        return CatalogMetadata::default();
    };
    decode_metadata(&bytes).unwrap_or_default()
}

pub(super) fn decode_metadata(bytes: &[u8]) -> Result<CatalogMetadata, CatalogError> {
    let mut metadata =
        serde_json::from_slice::<CatalogMetadata>(bytes).map_err(CatalogError::Json)?;
    // v1.2.1 stored translated warning strings; the review now compares the actual values.
    let mut local_preferences = Vec::new();
    metadata.conflicts.retain(|slug, markers| {
        markers.retain(|marker| {
            if let Some(key) = marker
                .strip_suffix(": 根目录建议未覆盖 Turbo 值")
                .or_else(|| marker.strip_suffix(": 根目录更新与 Turbo 修改冲突，保留 Turbo 值"))
            {
                local_preferences.push((slug.clone(), key.to_owned()));
                return false;
            }
            true
        });
        !markers.is_empty()
    });
    for (slug, key) in local_preferences {
        super::set_root_field_source(&mut metadata, &slug, &key, "用户");
    }
    Ok(metadata)
}

pub(super) fn write_metadata(
    fixed_path: &Path,
    metadata: &CatalogMetadata,
) -> Result<(), CatalogError> {
    let path = metadata_path(fixed_path);
    write_atomic(
        &path,
        &serde_json::to_vec_pretty(metadata).map_err(CatalogError::Json)?,
    )
}

fn string_field(model: &Value, key: &str) -> String {
    model
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

fn string_field_or(model: &Value, key: &str, fallback: &str) -> String {
    model
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or(fallback)
        .to_owned()
}

pub(super) fn set_string(model: &mut Value, key: &str, value: &str) {
    if let Some(object) = model.as_object_mut() {
        object.insert(key.to_owned(), Value::String(value.to_owned()));
    }
}

pub(super) fn set_number(model: &mut Value, key: &str, value: i64) {
    if let Some(object) = model.as_object_mut() {
        object.insert(key.to_owned(), serde_json::json!(value));
    }
}

pub(super) fn write_changed_model_fields(
    target: &mut Value,
    requested: &CatalogModel,
    normalized: &CatalogModel,
) {
    // Compare the editor's projections, then patch only explicit changes into the raw document.
    // In particular an absent compact limit must stay absent when editing the context window.
    let project = |model: &CatalogModel| {
        let mut value = json!({});
        write_model_fields(&mut value, model);
        value
    };
    let before = project(&model_from_value(target, requested.slug.clone()));
    let requested = project(requested);
    let effective = project(normalized);
    let (Some(old), Some(new), Some(raw)) = (
        before.as_object(),
        requested.as_object(),
        target.as_object_mut(),
    ) else {
        return;
    };
    for (key, val) in new {
        if old.get(key) != Some(val) {
            if let Some(final_value) = effective.get(key) {
                raw.insert(key.clone(), final_value.clone());
            } else {
                raw.remove(key);
            }
        }
    }
    for key in old.keys() {
        if !new.contains_key(key) {
            raw.remove(key);
        }
    }
}

pub(super) fn write_model_fields(target: &mut Value, model: &CatalogModel) {
    let Some(object) = target.as_object_mut() else {
        return;
    };
    object.insert("slug".to_owned(), Value::String(model.slug.clone()));
    object.insert(
        "display_name".to_owned(),
        Value::String(model.display_name.clone()),
    );
    object.insert(
        "description".to_owned(),
        Value::String(model.description.clone()),
    );
    object.insert(
        "visibility".to_owned(),
        Value::String(model.visibility.clone()),
    );
    object.insert("priority".to_owned(), json!(model.priority));
    insert_optional(object, "context_window", model.context_window);
    insert_optional(object, "max_context_window", model.max_context_window);
    insert_optional(
        object,
        "effective_context_window_percent",
        model.effective_context_window_percent,
    );
    insert_optional(
        object,
        "auto_compact_token_limit",
        model.auto_compact_token_limit,
    );
    if let Some(policy) = &model.truncation_policy {
        object.insert("truncation_policy".to_owned(), policy.clone());
    }
    object.insert("shell_type".to_owned(), json!(model.shell_type));
    object.insert(
        "support_verbosity".to_owned(),
        json!(model.support_verbosity),
    );
    object.insert("input_modalities".to_owned(), json!(model.input_modalities));
    object.insert(
        "supported_reasoning_levels".to_owned(),
        json!(model.supported_reasoning_levels),
    );
    insert_optional_string(
        object,
        "default_reasoning_level",
        model.default_reasoning_level.as_deref(),
    );
    object.insert(
        "supports_reasoning_summary_parameter".to_owned(),
        json!(model.supports_reasoning_summary_parameter),
    );
    insert_optional_string(
        object,
        "default_reasoning_summary",
        model.default_reasoning_summary.as_deref(),
    );
    object.insert("service_tiers".to_owned(), json!(model.service_tiers));
    insert_optional_string(
        object,
        "default_service_tier",
        model.default_service_tier.as_deref(),
    );
    object.insert(
        "use_responses_lite".to_owned(),
        json!(model.use_responses_lite),
    );
    object.insert(
        "prefer_websockets".to_owned(),
        json!(model.prefer_websockets),
    );
    object.insert(
        "supports_image_detail_original".to_owned(),
        json!(model.supports_image_detail_original),
    );
    object.insert(
        "supports_search_tool".to_owned(),
        json!(model.supports_search_tool),
    );
    object.insert(
        "supports_parallel_tool_calls".to_owned(),
        json!(model.supports_parallel_tool_calls),
    );
    insert_optional_string(object, "tool_mode", model.tool_mode.as_deref());
    object.insert(
        "experimental_supported_tools".to_owned(),
        json!(model.experimental_supported_tools),
    );
    insert_optional_string(
        object,
        "base_instructions",
        model.base_instructions.as_deref(),
    );
    insert_optional_string(
        object,
        "minimal_client_version",
        model.minimal_client_version.as_deref(),
    );
    object.insert("supported_in_api".to_owned(), json!(model.supported_in_api));
}

fn insert_optional<T: serde::Serialize>(
    object: &mut serde_json::Map<String, Value>,
    key: &str,
    value: Option<T>,
) {
    if let Some(value) = value {
        object.insert(key.to_owned(), json!(value));
    } else {
        object.remove(key);
    }
}

fn insert_optional_string(
    object: &mut serde_json::Map<String, Value>,
    key: &str,
    value: Option<&str>,
) {
    if let Some(value) = value {
        object.insert(key.to_owned(), Value::String(value.to_owned()));
    } else {
        object.remove(key);
    }
}

pub(super) fn read_catalog_pointer(config_path: &Path) -> Result<Option<PathBuf>, CatalogError> {
    let document = read_config(config_path)?;
    catalog_pointer(&document, config_path)
}

fn catalog_pointer(
    document: &DocumentMut,
    config_path: &Path,
) -> Result<Option<PathBuf>, CatalogError> {
    let config_dir = config_path.parent().unwrap_or_else(|| Path::new("."));
    let Some(item) = document.get("model_catalog_json") else {
        return Ok(None);
    };
    let path = item
        .as_str()
        .filter(|path| !path.trim().is_empty())
        .ok_or(CatalogError::InvalidPointer)?;
    Ok(Some(config_dir.join(path)))
}

pub(super) fn read_config(path: &Path) -> Result<DocumentMut, CatalogError> {
    fs::read_to_string(path)
        .map_err(CatalogError::Read)?
        .parse::<DocumentMut>()
        .map_err(CatalogError::Toml)
}

#[cfg(test)]
pub(super) fn write_catalog_pointer(
    config_path: &Path,
    pointer: Option<&Path>,
) -> Result<(), CatalogError> {
    let current = read_catalog_pointer(config_path)?;
    replace_catalog_pointer(config_path, current.as_deref(), pointer)
}

pub(super) fn replace_catalog_pointer(
    config_path: &Path,
    expected: Option<&Path>,
    pointer: Option<&Path>,
) -> Result<(), CatalogError> {
    edit_config(config_path, expected, |document| {
        set_pointer(document, pointer);
        Ok(())
    })
}

pub(super) fn set_pointer(document: &mut DocumentMut, pointer: Option<&Path>) {
    match pointer {
        Some(path) => {
            document.insert("model_catalog_json", value(path.display().to_string()));
        }
        None => {
            document.remove("model_catalog_json");
        }
    }
}

pub(super) fn edit_config(
    config_path: &Path,
    expected: Option<&Path>,
    edit: impl FnOnce(&mut DocumentMut) -> Result<(), CatalogError>,
) -> Result<(), CatalogError> {
    let source = fs::read_to_string(config_path).map_err(CatalogError::Read)?;
    let mut document = source.parse::<DocumentMut>().map_err(CatalogError::Toml)?;
    if catalog_pointer(&document, config_path)?.as_deref() != expected {
        return Err(CatalogError::OwnershipConflict);
    }
    let before = document.to_string();
    edit(&mut document)?;
    let updated = document.to_string();
    if fs::read(config_path).map_err(CatalogError::Read)? != source.as_bytes() {
        return Err(CatalogError::ContentChanged);
    }
    if updated != before {
        write_atomic(config_path, updated.as_bytes())?;
    }
    Ok(())
}

pub(super) fn read_record(path: &Path) -> Result<Option<OwnershipRecord>, CatalogError> {
    let Some(bytes) = read_optional(path)? else {
        return Ok(None);
    };
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(CatalogError::RecoveryJson)
}

pub(super) fn read_optional(path: &Path) -> Result<Option<Vec<u8>>, CatalogError> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(CatalogError::Read(error)),
    }
}

pub(super) fn write_record(path: &Path, record: &OwnershipRecord) -> Result<(), CatalogError> {
    write_atomic(
        path,
        &serde_json::to_vec(record).map_err(CatalogError::Json)?,
    )
}

pub(super) fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), CatalogError> {
    let parent = path
        .parent()
        .ok_or_else(|| CatalogError::Write(std::io::Error::other("target has no parent")))?;
    fs::create_dir_all(parent).map_err(CatalogError::Write)?;
    let mut temporary = NamedTempFile::new_in(parent).map_err(CatalogError::Write)?;
    temporary.write_all(bytes).map_err(CatalogError::Write)?;
    temporary
        .as_file()
        .sync_all()
        .map_err(CatalogError::Write)?;
    if let Ok(metadata) = fs::metadata(path) {
        temporary
            .as_file()
            .set_permissions(metadata.permissions())
            .map_err(CatalogError::Write)?;
    }
    temporary
        .persist(path)
        .map_err(|error| CatalogError::Write(error.error))?;
    Ok(())
}

pub(super) fn digest(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    format!("{:x}", Sha256::digest(bytes))
}
