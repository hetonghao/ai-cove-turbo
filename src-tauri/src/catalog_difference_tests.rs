use super::*;
use serde_json::json;
use std::{collections::BTreeMap, error::Error};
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
        let local = json!({"models":[{"slug":"alpha","priority":1,"display_name":"Local name","description":"description","visibility":"hide","shell_type":"shell_command","support_verbosity":true,"truncation_policy":{"mode":"tokens","limit":10000},"future_key":null}]});
        let mut builtin = local["models"][0].clone();
        builtin["priority"] = json!(3);
        builtin["display_name"] = json!("Codex name");
        builtin["description"] = json!("Codex description");
        builtin.as_object_mut().ok_or("model")?.remove("future_key");
        builtin["supports_search_tool"] = json!(true);
        builtin["visibility"] = json!("list");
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
fn review_and_badges_only_count_settings_offered_to_the_user() -> Result<(), Box<dyn Error>> {
    let f = Fixture::new()?;
    let review = catalog_differences(&f.home, &f.config, &f.recovery)?;
    let fields = &review.models["alpha"];
    assert_eq!(
        fields.iter().map(|d| d.field.as_str()).collect::<Vec<_>>(),
        ["description", "display_name"]
    );
    assert_eq!(fields[1].local, Some(json!("Local name")));
    assert_eq!(fields[1].codex, Some(json!("Codex name")));
    let status = read_catalog(&f.home, &f.config, &f.recovery, false, true, false)?;
    assert_eq!(status.difference_counts["alpha"], fields.len());
    resolve_catalog_differences(
        &f.home,
        &f.config,
        &f.recovery,
        &review.revision,
        &[
            choose("display_name", DifferenceChoice::Codex),
            choose("description", DifferenceChoice::Codex),
        ],
    )?;
    let remaining = catalog_differences(&f.home, &f.config, &f.recovery)?;
    assert!(remaining.models.is_empty());
    let status = read_catalog(&f.home, &f.config, &f.recovery, false, true, false)?;
    assert!(status.difference_counts.is_empty());
    assert_eq!(status.models[0].visibility, "hide");
    Ok(())
}

fn choose(field: &str, choice: DifferenceChoice) -> DifferenceDecision {
    DifferenceDecision {
        slug: "alpha".into(),
        field: field.into(),
        choice,
    }
}

#[test]
fn context_review_keeps_or_replaces_both_values_as_one_choice() -> Result<(), Box<dyn Error>> {
    let f = Fixture::new()?;
    let mut document: Value = serde_json::from_slice(&fs::read(&f.fixed)?)?;
    document["models"][0]["context_window"] = json!(1_000_000);
    document["models"][0]["max_context_window"] = json!(1_000_000);
    document["models"][0]["auto_compact_token_limit"] = json!(900_000);
    let before = serde_json::to_vec(&document)?;
    fs::write(&f.fixed, &before)?;
    let mut record = read_record(&f.recovery)?.ok_or("missing record")?;
    let official = record.root_fields.get_mut("alpha").ok_or("missing model")?;
    official.insert("context_window".into(), json!(272_000));
    official.insert("max_context_window".into(), json!(872_000));
    write_record(&f.recovery, &record)?;

    let read = || catalog_differences(&f.home, &f.config, &f.recovery);
    let save = |review: &CatalogDifferences, choices: &[DifferenceDecision]| {
        resolve_catalog_differences(&f.home, &f.config, &f.recovery, &review.revision, choices)
    };
    let review = read()?;
    let rows = &review.models["alpha"];
    assert_eq!(
        rows.iter()
            .filter(|row| matches!(row.field.as_str(), "context_window" | "max_context_window"))
            .count(),
        1
    );
    let context = rows
        .iter()
        .find(|row| row.field == "context_window")
        .ok_or("missing context")?;
    assert_eq!(
        context.codex,
        Some(json!({"context_window": 272_000, "max_context_window": 872_000}))
    );
    assert_eq!(
        context.local_after_limit,
        Some(json!({"context_window":872_000, "max_context_window":872_000}))
    );
    // Simulate a pre-cap Turbo that acknowledged the original 1M value without changing it.
    let mut metadata = read_metadata(&f.home);
    let old_stamp = digest(&serde_json::to_vec(&(
        &context.local,
        true,
        &context.codex,
        true,
    ))?);
    metadata
        .confirmed_local
        .entry("alpha".into())
        .or_default()
        .insert("field:context_window".into(), old_stamp);
    save_metadata(&f.home, &metadata)?;
    assert!(
        !read()?.models["alpha"]
            .iter()
            .find(|d| d.field == "context_window")
            .ok_or("context")?
            .kept
    );
    let status = || read_catalog(&f.home, &f.config, &f.recovery, false, true, false);
    assert_eq!(status()?.difference_counts["alpha"], 3);
    assert!(matches!(
        save(
            &review,
            &[choose("max_context_window", DifferenceChoice::Codex)]
        ),
        Err(CatalogError::ContentChanged)
    ));
    let changed = save(
        &review,
        &[choose("context_window", DifferenceChoice::Local)],
    )?;
    assert!(changed.contains("alpha"));
    let saved: Value = serde_json::from_slice(&fs::read(&f.fixed)?)?;
    assert_eq!(saved["models"][0]["context_window"], 872_000);
    assert_eq!(saved["models"][0]["max_context_window"], 872_000);
    assert_eq!(saved["models"][0]["auto_compact_token_limit"], 784_800);
    assert!(
        read()?.models["alpha"]
            .iter()
            .find(|d| d.field == "context_window")
            .ok_or("context")?
            .kept
    );
    assert_eq!(status()?.difference_counts["alpha"], 2);

    save(
        &read()?,
        &[
            choose("context_window", DifferenceChoice::Codex),
            choose("display_name", DifferenceChoice::Codex),
        ],
    )?;
    let saved: Value = serde_json::from_slice(&fs::read(&f.fixed)?)?;
    assert_eq!(saved["models"][0]["context_window"], 272_000);
    assert_eq!(saved["models"][0]["max_context_window"], 872_000);
    assert_eq!(saved["models"][0]["display_name"], "Codex name");
    Ok(())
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
    let counts = || {
        read_catalog(&f.home, &f.config, &f.recovery, false, true, false)
            .map(|status| status.difference_counts)
    };
    let ack = read()?;
    assert!(
        ack.models["alpha"]
            .iter()
            .any(|d| d.field == "display_name" && d.kept)
    );
    assert_eq!(counts()?["alpha"], 1);
    assert!(matches!(
        apply(&initial, &[choose("display_name", DifferenceChoice::Codex)]),
        Err(CatalogError::ContentChanged)
    ));
    apply(&ack, &[choose("description", DifferenceChoice::Codex)])?;
    let doc: Value = serde_json::from_slice(&fs::read(&f.fixed)?)?;
    assert_eq!(doc["models"][0]["display_name"], "Local name");
    assert_eq!(doc["models"][0]["description"], "Codex description");
    assert_eq!(doc["models"][0]["priority"], 1);
    assert_eq!(doc["models"][0].get("future_key"), Some(&Value::Null));
    assert_eq!(doc["models"][0]["visibility"], "hide");
    assert_eq!(read()?.models["alpha"].len(), 1);
    assert!(!counts()?.contains_key("alpha"));
    let mut record = read_record(&f.recovery)?.ok_or("missing record")?;
    record
        .root_fields
        .get_mut("alpha")
        .ok_or("missing model")?
        .insert("display_name".into(), json!("New Codex name"));
    write_record(&f.recovery, &record)?;
    assert!(!read()?.models["alpha"][0].kept);
    assert_eq!(counts()?["alpha"], 1);
    Ok(())
}

#[test]
fn one_sided_models_do_not_appear_in_reviews_or_counts() -> Result<(), Box<dyn Error>> {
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
    let original = serde_json::to_vec(&document)?;
    fs::write(&f.fixed, &original)?;
    let review = catalog_differences(&f.home, &f.config, &f.recovery)?;
    assert_eq!(
        review.models.keys().map(String::as_str).collect::<Vec<_>>(),
        ["alpha"]
    );
    let status = read_catalog(&f.home, &f.config, &f.recovery, false, true, false)?;
    assert_eq!(
        status.difference_counts,
        BTreeMap::from([("alpha".into(), 2)])
    );
    assert!(status.models.iter().any(|m| m.slug == "local-only"));
    assert!(!status.models.iter().any(|m| m.slug == "builtin-only"));
    for slug in ["local-only", "builtin-only"] {
        let decision = DifferenceDecision {
            slug: slug.into(),
            ..choose("display_name", DifferenceChoice::Codex)
        };
        assert!(matches!(
            resolve_catalog_differences(
                &f.home,
                &f.config,
                &f.recovery,
                &review.revision,
                &[decision]
            ),
            Err(CatalogError::ContentChanged)
        ));
    }
    assert_eq!(fs::read(&f.fixed)?, original);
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
                choose("supports_search_tool", DifferenceChoice::Codex)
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
    // Existing v1.2.2 users could explicitly adopt an omitted limit. Keep that choice on upgrade.
    fs::write(&f.fixed, serde_json::to_vec(&doc)?)?;
    let mut metadata = read_metadata(&f.home);
    set_root_field_source(
        &mut metadata,
        "alpha",
        "auto_compact_token_limit",
        "Codex 默认",
    );
    save_metadata(&f.home, &metadata)?;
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

#[test]
fn generated_descriptions_and_noneditable_fields_never_become_decisions() {
    use super::defaults::{Rule, rule};
    let official = json!("official");
    for generated in [
        "来自当前密钥可用模型列表",
        "Codex model alpha",
        "Codex 模型 alpha",
        "   ",
    ] {
        assert!(
            rule(
                "alpha",
                "description",
                Some(&json!(generated)),
                Some(&official)
            ) == Rule::Codex
        );
    }
    for custom in ["Codex 模型 alpha - 私用", "Codex model beta", "自定义描述"] {
        assert!(
            rule(
                "alpha",
                "description",
                Some(&json!(custom)),
                Some(&official)
            ) == Rule::Ask
        );
    }
    for key in [
        "base_instructions",
        "some_future_capability",
        "auto_compact_token_limit",
    ] {
        assert!(rule("alpha", key, Some(&json!(1)), None) == Rule::Local);
        assert!(rule("alpha", key, Some(&json!(1)), Some(&Value::Null)) == Rule::Codex);
    }
}

#[cfg(unix)]
#[test]
fn live_sync_applies_automatic_defaults_even_with_unchanged_reference_and_requires_no_second_write()
-> Result<(), Box<dyn Error>> {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new()?;
    let binary = f.home.join("codex-fixture");
    fs::write(
        &binary,
        "#!/bin/sh\ncase $1 in debug) cat \"${0%/*}/bundled.json\" ;; *) echo fixture ;; esac\n",
    )?;
    fs::set_permissions(&binary, fs::Permissions::from_mode(0o755))?;
    let local_before: Value = serde_json::from_slice(&fs::read(&f.fixed)?)?;
    let mut root = local_before.clone();
    let official = &mut root["models"][0];
    official["visibility"] = json!("list");
    official["description"] = json!("Official description");
    official["base_instructions"] = json!("official instructions");
    official["future_capability"] = Value::Null;
    official["supports_search_tool"] = json!(true);
    official["context_window"] = json!(272000);
    official["max_context_window"] = json!(872000);
    official["default_reasoning_level"] = json!("low");
    official["supported_reasoning_levels"] =
        json!([{"effort":"low","description":"Fast"},{"effort":"high","description":"Deep"}]);
    fs::write(f.home.join("bundled.json"), serde_json::to_vec(&root)?)?;
    let sync = || {
        sync_catalog_with_executable(
            &f.home,
            &f.config,
            &f.recovery,
            CatalogSyncOptions {
                expected_revision: "",
                loaded: true,
                request_verified: true,
                restart_required: false,
                bundled_executable: Some(&binary),
            },
        )
    };
    sync()?;
    let mut legacy = local_before;
    let model = &mut legacy["models"][0];
    model["description"] = json!("来自当前密钥可用模型列表");
    model["base_instructions"] = json!("old instructions");
    model["future_capability"] = json!(true);
    model["private_only"] = json!({"x":42});
    model["auto_compact_token_limit"] = json!(900000);
    model["context_window"] = json!(1000000);
    model["max_context_window"] = json!(1000000);
    model["default_reasoning_level"] = json!("high");
    model["supported_reasoning_levels"] =
        json!([{"effort":"high","description":"","private":7},"low"]);
    let custom = json!({"slug":"local-only","base_instructions":"private","shell_type":"shell_command","support_verbosity":true,"truncation_policy":{"mode":"tokens","limit":20}});
    legacy["models"]
        .as_array_mut()
        .ok_or("models")?
        .push(custom.clone());
    fs::write(&f.fixed, serde_json::to_vec(&legacy)?)?;
    let updated = sync()?;
    assert!(updated.restart_required && !updated.loaded && !updated.request_verified);
    let bytes = fs::read(&f.fixed)?;
    let doc: Value = serde_json::from_slice(&bytes)?;
    let m = &doc["models"][0];
    assert_eq!(m["description"], "Official description");
    assert_eq!(m["visibility"], "hide");
    assert_eq!(m["base_instructions"], "official instructions");
    assert_eq!(m.get("future_capability"), Some(&Value::Null));
    assert_eq!(m["private_only"], json!({"x":42}));
    assert_eq!(m["auto_compact_token_limit"], 900000);
    assert_eq!(m["default_reasoning_level"], "high");
    assert_eq!(
        m["supported_reasoning_levels"],
        json!([{"effort":"high","description":"Deep","private":7},{"effort":"low","description":"Fast"}])
    );
    assert_eq!(doc["models"][1], custom);
    let review = catalog_differences(&f.home, &f.config, &f.recovery)?;
    assert_eq!(
        review.models["alpha"]
            .iter()
            .map(|d| d.field.as_str())
            .collect::<Vec<_>>(),
        ["context_window"]
    );
    assert_eq!(updated.difference_counts["alpha"], 1);
    let metadata = read_metadata(&f.home);
    let repeated = sync()?;
    assert!(!repeated.restart_required && repeated.loaded);
    assert_eq!(fs::read(&f.fixed)?, bytes);
    assert_eq!(read_metadata(&f.home), metadata);
    resolve_catalog_differences(
        &f.home,
        &f.config,
        &f.recovery,
        &review.revision,
        &[choose("context_window", DifferenceChoice::Codex)],
    )?;
    let doc: Value = serde_json::from_slice(&fs::read(&f.fixed)?)?;
    assert_eq!(doc["models"][0]["context_window"], 272000);
    assert_eq!(doc["models"][0]["auto_compact_token_limit"], 244800);
    root["models"][0]["description"] = json!("New official description");
    fs::write(f.home.join("bundled.json"), serde_json::to_vec(&root)?)?;
    assert_eq!(sync()?.models[0].description, "New official description");
    let mut doc: Value = serde_json::from_slice(&fs::read(&f.fixed)?)?;
    doc["models"][0]["description"] = json!("My edited description");
    fs::write(&f.fixed, serde_json::to_vec(&doc)?)?;
    assert_eq!(sync()?.models[0].description, "My edited description");
    assert!(
        catalog_differences(&f.home, &f.config, &f.recovery)?.models["alpha"]
            .iter()
            .any(|d| d.field == "description")
    );
    Ok(())
}

#[test]
fn choosing_reasoning_changes_membership_without_asking_about_descriptions_or_the_default()
-> Result<(), Box<dyn Error>> {
    let f = Fixture::new()?;
    let mut doc: Value = serde_json::from_slice(&fs::read(&f.fixed)?)?;
    doc["models"][0]["supported_reasoning_levels"] =
        json!(["high", {"effort":"low", "local_note":1}, "custom"]);
    doc["models"][0]["default_reasoning_level"] = json!("high");
    fs::write(&f.fixed, serde_json::to_vec(&doc)?)?;
    let mut record = read_record(&f.recovery)?.ok_or("record")?;
    let root = record.root_fields.get_mut("alpha").ok_or("alpha")?;
    root.insert("supported_reasoning_levels".into(), json!([{"effort":"medium","description":"Official medium"},{"effort":"low","description":"Official low"}]));
    root.insert("default_reasoning_level".into(), json!("medium"));
    write_record(&f.recovery, &record)?;
    let review = catalog_differences(&f.home, &f.config, &f.recovery)?;
    let diffs = &review.models["alpha"];
    let d = diffs
        .iter()
        .find(|d| d.field == "supported_reasoning_levels")
        .ok_or("missing effort choice")?;
    assert_eq!(d.local, Some(json!(["low", "high"])));
    assert_eq!(d.codex, Some(json!(["low", "medium"])));
    assert!(!diffs.iter().any(|d| d.field == "default_reasoning_level"));
    resolve_catalog_differences(
        &f.home,
        &f.config,
        &f.recovery,
        &review.revision,
        &[choose(
            "supported_reasoning_levels",
            DifferenceChoice::Codex,
        )],
    )?;
    let doc: Value = serde_json::from_slice(&fs::read(&f.fixed)?)?;
    let m = &doc["models"][0];
    assert_eq!(
        m["supported_reasoning_levels"],
        json!([{"effort":"low","description":"Official low","local_note":1},"custom",{"effort":"medium","description":"Official medium"}])
    );
    assert_eq!(m["default_reasoning_level"], "medium");
    assert!(
        !catalog_differences(&f.home, &f.config, &f.recovery)?.models["alpha"]
            .iter()
            .any(|d| d.field == "supported_reasoning_levels")
    );
    Ok(())
}

#[test]
fn ordinary_editor_save_keeps_an_official_limit_and_resolves_a_blank_description()
-> Result<(), Box<dyn Error>> {
    let f = Fixture::new()?;
    let mut record = read_record(&f.recovery)?.ok_or("record")?;
    let root = record.root_fields.get_mut("alpha").ok_or("alpha")?;
    root.insert("auto_compact_token_limit".into(), json!(195000));
    root.insert("description".into(), json!("Official description"));
    write_record(&f.recovery, &record)?;
    let mut doc: Value = serde_json::from_slice(&fs::read(&f.fixed)?)?;
    let m = &mut doc["models"][0];
    m["context_window"] = json!(200000);
    m["max_context_window"] = json!(300000);
    m["auto_compact_token_limit"] = json!(195000);
    m["supported_reasoning_levels"] = json!(["low"]);
    m["default_reasoning_level"] = json!("low");
    fs::write(&f.fixed, serde_json::to_vec(&doc)?)?;
    let status = read_catalog(&f.home, &f.config, &f.recovery, false, true, false)?;
    let mut models = status.models;
    models[0].description.clear();
    let next = save_catalog_models(&f.home, &f.config, &f.recovery, &models, &status.revision)?;
    assert_eq!(next.models[0].description, "Official description");
    assert_eq!(next.models[0].auto_compact_token_limit, Some(195000));
    Ok(())
}

#[test]
fn editor_and_preview_bound_changed_windows_by_slug_using_the_official_snapshot()
-> Result<(), Box<dyn Error>> {
    let f = Fixture::new()?;
    let mut doc: Value = serde_json::from_slice(&fs::read(&f.fixed)?)?;
    let model = &mut doc["models"][0];
    model["context_window"] = json!(200_000);
    model["max_context_window"] = json!(300_000);
    model["supported_reasoning_levels"] = json!(["low"]);
    model["default_reasoning_level"] = json!("low");
    let mut sibling = model.clone();
    sibling["slug"] = json!("unchanged");
    let mut custom = sibling.clone();
    custom["slug"] = json!("custom");
    doc["models"]
        .as_array_mut()
        .ok_or("models")?
        .extend([sibling, custom]);
    fs::write(&f.fixed, serde_json::to_vec(&doc)?)?;
    let mut record = read_record(&f.recovery)?.ok_or("record")?;
    let fields = record.root_fields.get_mut("alpha").ok_or("alpha")?;
    fields.insert("max_context_window".into(), json!(872_000));
    record.root_fields.insert(
        "unchanged".into(),
        BTreeMap::from([("max_context_window".into(), json!(160_000))]),
    );
    write_record(&f.recovery, &record)?;
    let status = read_catalog(&f.home, &f.config, &f.recovery, false, true, false)?;
    assert_eq!(status.codex_context_limits["alpha"], 872_000);
    assert!(!status.codex_context_limits.contains_key("custom"));

    let mut edits = status.models;
    for m in edits.iter_mut().filter(|m| m.slug != "unchanged") {
        m.context_window = Some(1_000_000);
        m.max_context_window = Some(1_000_000);
        m.auto_compact_token_limit = Some(900_000);
    }
    let (preview, _) = preview_catalog_models(
        &f.home,
        &f.config,
        &f.recovery,
        &edits,
        &status.revision,
        &[],
    )?;
    let saved = save_catalog_models(&f.home, &f.config, &f.recovery, &edits, &status.revision)?;
    assert_eq!(preview, saved.revision);
    let model = |slug: &str| saved.models.iter().find(|m| m.slug == slug).ok_or("model");
    let alpha = model("alpha")?;
    assert_eq!(
        (
            alpha.context_window,
            alpha.max_context_window,
            alpha.auto_compact_token_limit
        ),
        (Some(872_000), Some(872_000), Some(784_800))
    );
    assert_eq!(model("unchanged")?.max_context_window, Some(300_000));
    assert_eq!(model("custom")?.context_window, Some(1_000_000));
    Ok(())
}

#[test]
fn keeping_a_legal_window_only_lowers_its_excess_ceiling() -> Result<(), Box<dyn Error>> {
    let f = Fixture::new()?;
    let mut doc: Value = serde_json::from_slice(&fs::read(&f.fixed)?)?;
    doc["models"][0]["context_window"] = json!(32_000);
    doc["models"][0]["max_context_window"] = json!(1_000_000);
    let mut record = read_record(&f.recovery)?.ok_or("record")?;
    // Codex supplies only the maximum for this small-window model.
    record
        .root_fields
        .get_mut("alpha")
        .ok_or("alpha")?
        .insert("max_context_window".into(), json!(64_000));
    fs::write(&f.fixed, serde_json::to_vec(&doc)?)?;
    write_record(&f.recovery, &record)?;
    let review = catalog_differences(&f.home, &f.config, &f.recovery)?;
    resolve_catalog_differences(
        &f.home,
        &f.config,
        &f.recovery,
        &review.revision,
        &[choose("context_window", DifferenceChoice::Local)],
    )?;
    let saved: Value = serde_json::from_slice(&fs::read(&f.fixed)?)?;
    assert_eq!(saved["models"][0]["context_window"], 32_000);
    assert_eq!(saved["models"][0]["max_context_window"], 64_000);
    assert!(saved["models"][0].get("auto_compact_token_limit").is_none());
    Ok(())
}
