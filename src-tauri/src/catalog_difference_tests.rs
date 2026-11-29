use super::*;
use serde_json::json;
use std::error::Error;
use tempfile::{TempDir, tempdir};

struct Fixture {
    _dir: TempDir,
    home: PathBuf,
    config: PathBuf,
    recovery: PathBuf,
    fixed: PathBuf,
}
impl Fixture {
    fn new() -> Result<Self, Box<dyn Error>> {
        let dir = tempdir()?;
        let home = dir.path().to_owned();
        let fixed = fixed_catalog_path(&home);
        fs::create_dir_all(fixed.parent().ok_or("missing parent")?)?;
        let config = home.join("config.toml");
        let recovery = home.join("recovery.json");
        fs::write(&config, "")?;
        write_catalog_pointer(&config, Some(&fixed))?;
        let local = json!({"models":[{"slug":"alpha","priority":1,"display_name":"Local name","description":"description","visibility":"list","shell_type":"shell_command","support_verbosity":true,"truncation_policy":{"mode":"tokens","limit":10000},"future_key":null}]});
        let mut builtin = local["models"][0].clone();
        builtin["priority"] = json!(3);
        builtin["display_name"] = json!("Codex name");
        builtin.as_object_mut().ok_or("model")?.remove("future_key");
        builtin["supports_search_tool"] = json!(true);
        let root_fields = root_fields_from_document(&json!({"models":[builtin]}));
        fs::write(&fixed, serde_json::to_vec(&local)?)?;
        fs::write(
            &recovery,
            serde_json::to_vec(
                &json!({"config_path":config,"fixed_path":fixed,"original_model_catalog_json":null,"source_path":null,"baseline_models":[],"root_fields":root_fields,"root_slugs":["alpha"],"released":false}),
            )?,
        )?;
        save_metadata(
            &home,
            &CatalogMetadata {
                root_available: true,
                root_source_type: Some("bundled_cli".into()),
                ..CatalogMetadata::default()
            },
        )?;
        Ok(Self {
            _dir: dir,
            home,
            config,
            recovery,
            fixed,
        })
    }
}

#[test]
fn lists_every_raw_field_except_priority_without_legacy_conflict_markers()
-> Result<(), Box<dyn Error>> {
    let f = Fixture::new()?;
    let review = catalog_differences(&f.home, &f.config, &f.recovery)?;
    let fields = &review.models["alpha"];
    assert_eq!(
        fields
            .iter()
            .map(|d| d.field.as_deref())
            .collect::<Vec<_>>(),
        [
            Some("display_name"),
            Some("future_key"),
            Some("supports_search_tool")
        ]
    );
    assert_eq!(fields[0].local, Some(json!("Local name")));
    assert_eq!(fields[0].codex, Some(json!("Codex name")));
    assert_eq!(fields[1].local, Some(Value::Null));
    assert_eq!(fields[1].codex, None);
    Ok(())
}

fn choose(field: &str, choice: DifferenceChoice) -> DifferenceDecision {
    DifferenceDecision {
        slug: "alpha".into(),
        field: Some(field.into()),
        choice,
    }
}

#[test]
fn retaining_then_adopting_one_field_preserves_other_settings_and_rejects_an_old_review()
-> Result<(), Box<dyn Error>> {
    let f = Fixture::new()?;
    let read = || catalog_differences(&f.home, &f.config, &f.recovery);
    let apply = |review: &CatalogDifferences, choices: &[DifferenceDecision]| {
        resolve_catalog_differences(&f.home, &f.config, &f.recovery, &review.revision, choices)
    };
    let before = fs::read(&f.fixed)?;
    let initial = read()?;
    let kept = apply(&initial, &[choose("display_name", DifferenceChoice::Local)])?;
    assert!(kept.is_empty());
    assert_eq!(fs::read(&f.fixed)?, before);
    let ack = read()?;
    assert!(ack.models["alpha"][0].kept);
    assert!(matches!(
        apply(&initial, &[choose("display_name", DifferenceChoice::Codex)]),
        Err(CatalogError::ContentChanged)
    ));
    apply(
        &ack,
        &[
            choose("future_key", DifferenceChoice::Codex),
            choose("supports_search_tool", DifferenceChoice::Codex),
        ],
    )?;
    let doc: Value = serde_json::from_slice(&fs::read(&f.fixed)?)?;
    assert_eq!(doc["models"][0]["display_name"], "Local name");
    assert_eq!(doc["models"][0]["priority"], 1);
    assert!(doc["models"][0].get("future_key").is_none());
    assert_eq!(doc["models"][0]["supports_search_tool"], true);
    assert_eq!(read()?.models["alpha"].len(), 1);
    let mut record = read_record(&f.recovery)?.ok_or("missing record")?;
    record
        .root_fields
        .get_mut("alpha")
        .ok_or("missing model")?
        .insert("display_name".into(), json!("New Codex name"));
    write_record(&f.recovery, &record)?;
    assert!(!read()?.models["alpha"][0].kept);
    Ok(())
}

#[test]
fn one_sided_models_are_explicit_whole_entry_decisions() -> Result<(), Box<dyn Error>> {
    let f = Fixture::new()?;
    let mut record = read_record(&f.recovery)?.ok_or("record")?;
    let template = record.root_fields["alpha"].clone();
    record
        .root_fields
        .insert("builtin-only".into(), template.clone());
    write_record(&f.recovery, &record)?;
    let mut document: Value = serde_json::from_slice(&fs::read(&f.fixed)?)?;
    let mut custom = document["models"][0].clone();
    custom["slug"] = json!("local-only");
    document["models"]
        .as_array_mut()
        .ok_or("models")?
        .push(custom);
    fs::write(&f.fixed, serde_json::to_vec(&document)?)?;
    let review = catalog_differences(&f.home, &f.config, &f.recovery)?;
    assert!(review.models["local-only"][0].codex.is_none());
    assert!(review.models["builtin-only"][0].local.is_none());
    let model = |slug: &str, choice| DifferenceDecision {
        slug: slug.into(),
        field: None,
        choice,
    };
    resolve_catalog_differences(
        &f.home,
        &f.config,
        &f.recovery,
        &review.revision,
        &[model("builtin-only", DifferenceChoice::Local)],
    )?;
    let current = catalog_differences(&f.home, &f.config, &f.recovery)?;
    resolve_catalog_differences(
        &f.home,
        &f.config,
        &f.recovery,
        &current.revision,
        &[
            model("builtin-only", DifferenceChoice::Codex),
            model("local-only", DifferenceChoice::Codex),
        ],
    )?;
    let after = catalog_differences(&f.home, &f.config, &f.recovery)?;
    assert!(!after.models.contains_key("builtin-only"));
    assert!(!after.models.contains_key("local-only"));
    Ok(())
}

#[test]
fn invalid_batch_or_unavailable_defaults_never_partially_write() -> Result<(), Box<dyn Error>> {
    let f = Fixture::new()?;
    let before = fs::read(&f.fixed)?;
    let m = read_metadata(&f.home);
    let review = catalog_differences(&f.home, &f.config, &f.recovery)?;
    let apply = |r: &CatalogDifferences, choices: &[DifferenceDecision]| {
        resolve_catalog_differences(&f.home, &f.config, &f.recovery, &r.revision, choices)
    };
    assert!(
        apply(
            &review,
            &[
                choose("display_name", DifferenceChoice::Local),
                choose("priority", DifferenceChoice::Codex)
            ]
        )
        .is_err()
    );
    assert_eq!(m, read_metadata(&f.home));
    assert_eq!(before, fs::read(&f.fixed)?);
    save_metadata(
        &f.home,
        &CatalogMetadata {
            root_available: false,
            ..m
        },
    )?;
    let offline = catalog_differences(&f.home, &f.config, &f.recovery)?;
    assert!(!offline.root_available);
    assert!(matches!(
        apply(&offline, &[choose("display_name", DifferenceChoice::Codex)]),
        Err(CatalogError::SourceUnavailable)
    ));
    assert_eq!(before, fs::read(&f.fixed)?);
    Ok(())
}

#[test]
fn editing_context_does_not_rematerialize_an_accepted_absent_compact_limit()
-> Result<(), Box<dyn Error>> {
    let f = Fixture::new()?;
    let mut doc: Value = serde_json::from_slice(&fs::read(&f.fixed)?)?;
    let local = &mut doc["models"][0];
    local["context_window"] = json!(200000);
    local["max_context_window"] = json!(500000);
    local["default_reasoning_level"] = json!("low");
    local["supported_reasoning_levels"] = json!([{"effort":"low","description":""}]);
    local["auto_compact_token_limit"] = json!(180000);
    fs::write(&f.fixed, serde_json::to_vec(&doc)?)?;
    let review = catalog_differences(&f.home, &f.config, &f.recovery)?;
    resolve_catalog_differences(
        &f.home,
        &f.config,
        &f.recovery,
        &review.revision,
        &[choose("auto_compact_token_limit", DifferenceChoice::Codex)],
    )?;
    let status = read_catalog(&f.home, &f.config, &f.recovery, true, false, false)?;
    let mut models = status.models;
    models[0].description = "only the description changed".into();
    models[0].context_window = Some(180_000);
    let saved = save_catalog_models(&f.home, &f.config, &f.recovery, &models, &status.revision)?;
    assert_eq!(
        saved.models[0]
            .field_sources
            .get("autoCompactTokenLimit")
            .map(String::as_str),
        Some("Codex 默认")
    );
    let mut reopened = saved.models;
    reopened[0].context_window = Some(160_000);
    save_catalog_models(&f.home, &f.config, &f.recovery, &reopened, &saved.revision)?;
    let written: Value = serde_json::from_slice(&fs::read(&f.fixed)?)?;
    assert!(
        written["models"][0]
            .get("auto_compact_token_limit")
            .is_none()
    );
    assert_eq!(
        written["models"][0]["description"],
        "only the description changed"
    );
    Ok(())
}

#[test]
fn changing_ownership_or_root_after_preparation_blocks_the_write() -> Result<(), Box<dyn Error>> {
    let f = Fixture::new()?;
    let before = fs::read(&f.fixed)?;
    let metadata = read_metadata(&f.home);
    let review = catalog_differences(&f.home, &f.config, &f.recovery)?;
    let prepared = prepare_catalog_differences(
        &f.home,
        &f.config,
        &f.recovery,
        &review.revision,
        &[choose("display_name", DifferenceChoice::Codex)],
    )?;
    write_catalog_pointer(&f.config, Some(&f.home.join("elsewhere.json")))?;
    assert!(matches!(
        prepared.check_current(&f.config, &f.recovery),
        Err(CatalogError::OwnershipConflict)
    ));
    write_catalog_pointer(&f.config, Some(&f.fixed))?;
    let mut record = read_record(&f.recovery)?.ok_or("missing record")?;
    record
        .root_fields
        .get_mut("alpha")
        .ok_or("alpha")?
        .insert("display_name".into(), json!("new default"));
    write_record(&f.recovery, &record)?;
    assert!(matches!(
        prepared.check_current(&f.config, &f.recovery),
        Err(CatalogError::ContentChanged)
    ));
    assert_eq!(fs::read(&f.fixed)?, before);
    assert_eq!(read_metadata(&f.home), metadata);
    Ok(())
}

#[test]
fn legacy_model_can_adopt_a_display_field_without_changing_its_partial_capabilities()
-> Result<(), Box<dyn Error>> {
    let f = Fixture::new()?;
    let mut doc: Value = serde_json::from_slice(&fs::read(&f.fixed)?)?;
    doc["models"][0]["context_window"] = json!(200000);
    fs::write(&f.fixed, serde_json::to_vec(&doc)?)?;
    let review = catalog_differences(&f.home, &f.config, &f.recovery)?;
    resolve_catalog_differences(
        &f.home,
        &f.config,
        &f.recovery,
        &review.revision,
        &[choose("display_name", DifferenceChoice::Codex)],
    )?;
    let written: Value = serde_json::from_slice(&fs::read(&f.fixed)?)?;
    assert_eq!(written["models"][0]["display_name"], "Codex name");
    assert!(written["models"][0].get("max_context_window").is_none());
    Ok(())
}

#[test]
fn review_preserves_unknown_metadata_and_recovery_never_switches_the_active_pointer()
-> Result<(), Box<dyn Error>> {
    let f = Fixture::new()?;
    let original = fs::read(&f.fixed)?;
    let meta = catalog_storage::metadata_path(&f.fixed);
    let review = catalog_differences(&f.home, &f.config, &f.recovery)?;
    let choices = [choose("display_name", DifferenceChoice::Codex)];
    let prepared =
        prepare_catalog_differences(&f.home, &f.config, &f.recovery, &review.revision, &choices)?;
    let mut raw: Value = serde_json::from_slice(&fs::read(&meta)?)?;
    raw["new_metadata_key"] = json!([1, 2]);
    fs::write(&meta, serde_json::to_vec(&raw)?)?;
    assert!(matches!(
        prepared.check_current(&f.config, &f.recovery),
        Err(CatalogError::ContentChanged)
    ));
    resolve_catalog_differences(&f.home, &f.config, &f.recovery, &review.revision, &choices)?;
    let saved = fs::read(&f.fixed)?;
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(&meta)?)?["new_metadata_key"],
        json!([1, 2])
    );
    let elsewhere = f.home.join("elsewhere.json");
    write_catalog_pointer(&f.config, Some(&elsewhere))?;
    undo_review_write(&f.home, &f.config, &f.recovery, &digest(&saved), &original)?;
    assert_eq!(fs::read(&f.fixed)?, original);
    assert_eq!(read_catalog_pointer(&f.config)?, Some(elsewhere));
    fs::write(&f.fixed, b"external change")?;
    assert!(matches!(
        undo_review_write(&f.home, &f.config, &f.recovery, &digest(&saved), &original),
        Err(CatalogError::ContentChanged)
    ));
    assert_eq!(fs::read(&f.fixed)?, b"external change");
    Ok(())
}
