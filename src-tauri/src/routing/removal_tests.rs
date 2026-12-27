use super::*;
use std::{error::Error, path::Path};

type TestResult = std::result::Result<(), Box<dyn Error>>;

fn put(home: &Path, name: &str, source: &str) -> TestResult {
    let file = home.join(name);
    fs::create_dir_all(file.parent().ok_or("directory")?)?;
    fs::write(file, source)?;
    Ok(())
}

fn read(home: &Path, name: &str) -> Result<Value> {
    super::super::read_json(&home.join(name))?.ok_or_else(|| "missing file".into())
}

fn deleting(app: &mut Manager, names: &[&str]) -> Result<CandidateRemovalPreview> {
    let catalog = app.state().catalog;
    let ids = catalog
        .models
        .into_iter()
        .filter(|m| names.contains(&m.raw_model_id.as_str()))
        .map(|m| m.candidate_id)
        .collect();
    app.preview_candidate_removal(catalog.revision, ids)
}

fn confirm(app: &mut Manager, preview: &CandidateRemovalPreview, agents: &[Agent]) -> Result<()> {
    app.apply_candidate_removal(
        &preview.ticket,
        &agents.iter().copied().collect(),
        |_, _| {},
    )
}

#[test]
fn pi_repair_does_not_delete_a_namesake_on_a_second_cove_provider() -> TestResult {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path();
    let mut app = prepared(home)?;
    let file = ".pi/agent/settings.json";
    put(
        home,
        file,
        r#"{"defaultProvider":"first","defaultModel":"writer"}"#,
    )?;
    let models = ".pi/agent/models.json";
    put(
        home,
        models,
        r#"{"providers":{"first":{"baseUrl":"https://api.ai-cove.com/v1","models":[{"id":"reviewer"}]},"second":{"baseUrl":"https://api.ai-cove.com/v1","models":[{"id":"writer"}]}}}"#,
    )?;
    app.auto_connect(false, false);
    let before = fs::read(home.join(models))?;
    let view = json!(app.preview_removing_model(Agent::Pi, "writer", None, &Default::default())?);
    let key = field(&view, "/references/0/key")?.as_str().ok_or("key")?;
    assert_eq!(view["references"][0]["missing"], true);
    let preview = app.preview_removing_model(
        Agent::Pi,
        "writer",
        None,
        &[(key.into(), "reviewer".into())].into(),
    )?;
    let files: [std::path::PathBuf; 1] =
        serde_json::from_value(field(&json!(preview), "/files")?.clone())?;
    assert_eq!(files, [home.join(file)]);
    app.apply_model_removal(&preview.ticket)?;
    assert_eq!(read(home, file)?["defaultModel"], "reviewer");
    assert_eq!(fs::read(home.join(models))?, before);
    app.shutdown()?;
    Ok(())
}

#[test]
fn stale_pi_default_is_repairable_without_recreating_a_model() -> TestResult {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path();
    let file = ".pi/agent/settings.json";
    let settings = r#"{"defaultProvider":"cove","defaultModel":"writer","unrelated":true}"#;
    put(home, file, settings)?;
    put(
        home,
        ".pi/agent/models.json",
        r#"{"providers":{
        "cove":{"baseUrl":"https://api.ai-cove.com/v1","models":[{"id":"extra"},{"id":"reviewer"}]},
        "elsewhere":{"baseUrl":"https://vendor.example/v1","models":[{"id":"foreign"}]}}}"#,
    )?;
    let mut app = prepared(home)?;
    app.auto_connect(false, false);
    let preview = deleting(&mut app, &["writer"])?;
    let view = json!(preview);
    let reference = field(&view, "/agents/pi/references/0")?;
    assert_eq!(reference["modelId"], "writer");
    assert_eq!(reference["missing"], true);
    assert_eq!(reference["choices"], json!(["reviewer", "extra"]));
    assert_eq!(view["agents"]["pi"]["models"], json!([]));
    assert_eq!(fs::read_to_string(home.join(file))?, settings);
    let key = reference["key"].as_str().ok_or("key")?;
    let catalog = app.state().catalog;
    let ids = || {
        catalog
            .models
            .iter()
            .filter(|m| m.raw_model_id == "writer")
            .map(|m| m.candidate_id.clone())
            .collect()
    };
    let pick = |id: &str| [(key.to_owned(), id.to_owned())].into();
    for invalid in ["foreign", "writer", "not-configured"] {
        assert!(
            app.preview_replacing_candidates(catalog.revision, ids(), &pick(invalid))
                .is_err()
        );
    }
    let preview = app.preview_replacing_candidates(catalog.revision, ids(), &pick("reviewer"))?;
    let view = json!(preview);
    assert_eq!(field(&view, "/agents/pi/models")?, &json!(["writer"]));
    let files: [std::path::PathBuf; 1] =
        serde_json::from_value(field(&view, "/agents/pi/files")?.clone())?;
    assert_eq!(files, [home.join(file)]);
    let version = app
        .registry
        .find("pi-native")
        .ok_or("missing Pi")?
        .version
        .clone();
    assert_eq!(fs::read_to_string(home.join(file))?, settings);
    confirm(&mut app, &preview, &[Agent::Pi])?;
    assert_eq!(
        app.registry.find("pi-native").ok_or("lost Pi")?.version,
        version
    );
    assert_eq!(app.state().catalog.models.len(), 1);
    app.shutdown()?;
    assert_eq!(
        read(home, file)?,
        json!({"defaultProvider":"cove","defaultModel":"reviewer","unrelated":true})
    );
    assert_eq!(
        configured_models(&app, Agent::Pi, false)?,
        ["extra", "reviewer"]
    );
    Ok(())
}

#[test]
fn codex_default_review_and_subagent_are_replaced_independently_before_hiding() -> TestResult {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path();
    let mut app = prepared(home)?;
    let file = ".codex/config.toml";
    let catalog = crate::catalog::fixed_catalog_path(home);
    let source = format!(
        "model_provider='cove'\nmodel='writer'\nreview_model='writer'\nmodel_catalog_json='{}'\n[agents]\ndefault_subagent_model='writer'\n[model_providers.cove]\nbase_url='https://api.ai-cove.com/v1'\n",
        catalog.display()
    );
    put(home, file, &source)?;
    put(
        home,
        ".codex/model-catalogs/ai_cove_turbo.json",
        r#"{"models":[{"slug":"writer"},{"slug":"other"},{"slug":"hidden","visibility":"hide"},{"slug":"reviewer"}]}"#,
    )?;
    let first = deleting(&mut app, &["writer"])?;
    let view = json!(first);
    let refs = field(&view, "/agents/codex/references")?
        .as_array()
        .ok_or("roles")?;
    assert_eq!(refs.len(), 3);
    let mut picks = std::collections::BTreeMap::new();
    for r in refs {
        assert_eq!(r["choices"], json!(["reviewer", "other"]));
        let id = if r["label"] == "审查模型" {
            "reviewer"
        } else {
            "other"
        };
        picks.insert(r["key"].as_str().ok_or("key")?.to_owned(), id.to_owned());
    }
    let choice = choose(&app, Agent::Codex)?;
    let ids = choice.model_ids.into_iter().take(1).collect();
    let preview = app.preview_replacing_candidates(choice.revision, ids, &picks)?;
    assert_eq!(fs::read_to_string(home.join(file))?, source);
    confirm(&mut app, &preview, &[Agent::Codex])?;
    let cfg = fs::read_to_string(home.join(file))?.parse::<toml_edit::DocumentMut>()?;
    assert_eq!(cfg["model"].as_str(), Some("other"));
    assert_eq!(cfg["review_model"].as_str(), Some("reviewer"));
    assert_eq!(
        cfg["agents"]["default_subagent_model"].as_str(),
        Some("other")
    );
    assert_eq!(
        read(home, ".codex/model-catalogs/ai_cove_turbo.json")?["models"][0]["visibility"],
        "hide"
    );
    Ok(())
}

#[test]
fn manual_opencode_replaces_default_and_role_without_losing_the_assignment() -> TestResult {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path();
    let mut app = prepared(home)?;
    let mut request = choose(&app, Agent::Opencode)?;
    request.default_id = request.model_ids.first().cloned();
    request
        .roles
        .insert("plan".into(), request.default_id.clone().ok_or("writer")?);
    let first = app.preview(&request)?;
    let id = app.apply(&first.ticket)?;
    let preview = deleting(&mut app, &["writer"])?;
    let view = json!(preview);
    let refs = field(&view, "/agents/opencode/references")?
        .as_array()
        .ok_or("refs")?;
    assert_eq!(refs.len(), 2);
    let mut picks = std::collections::BTreeMap::new();
    let ids = || request.model_ids.iter().take(1).cloned().collect();
    for (i, r) in refs.iter().enumerate() {
        picks.insert(
            r["key"].as_str().ok_or("key")?.to_owned(),
            "reviewer".to_owned(),
        );
        let p = app.preview_replacing_candidates(request.revision, ids(), &picks)?;
        if i == 0 {
            assert_eq!(json!(p)["agents"]["opencode"]["models"], json!([]));
        } else {
            confirm(&mut app, &p, &[Agent::Opencode])?;
        }
    }
    let config = read(home, ".config/opencode/opencode.json")?;
    assert!(
        config["model"]
            .as_str()
            .is_some_and(|v| v.ends_with("/reviewer"))
    );
    assert_eq!(config["model"], config["agent"]["plan"]["model"]);
    assert_eq!(
        configured_models(&app, Agent::Opencode, true)?,
        ["reviewer"]
    );
    assert!(app.registry.find(&id).is_some());
    app.shutdown()?;
    app.listen("http://127.0.0.1:34910/v1");
    app.recover();
    app.resume();
    assert_eq!(
        read(home, ".config/opencode/opencode.json")?["model"],
        config["model"]
    );
    app.shutdown()?;
    Ok(())
}

#[test]
fn stale_opencode_model_needs_both_default_and_role_choices() -> TestResult {
    let tmp = tempfile::tempdir()?;
    let mut app = prepared(tmp.path())?;
    let file = ".config/opencode/opencode.json";
    let original = r#"{"provider":{"cove":{"options":{"baseURL":"https://api.ai-cove.com/v1"},"models":{"reviewer":{}}}},"model":"cove/writer","agent":{"plan":{"model":"cove/writer"}}}"#;
    put(tmp.path(), file, original)?;
    let initial = json!(deleting(&mut app, &["writer"])?);
    let refs = field(&initial, "/agents/opencode/references")?
        .as_array()
        .ok_or("references")?;
    assert_eq!(refs.len(), 2);
    let selection = choose(&app, Agent::Opencode)?;
    let mut picks = std::collections::BTreeMap::new();
    for (index, r) in refs.iter().enumerate() {
        picks.insert(
            r["key"].as_str().ok_or("ref")?.to_owned(),
            "reviewer".to_owned(),
        );
        let ids = selection.model_ids.iter().take(1).cloned().collect();
        let preview = app.preview_replacing_candidates(selection.revision, ids, &picks)?;
        if index == 0 {
            assert_eq!(json!(preview)["agents"]["opencode"]["models"], json!([]));
            assert!(confirm(&mut app, &preview, &[Agent::Opencode]).is_err());
            assert_eq!(fs::read_to_string(tmp.path().join(file))?, original);
        } else {
            confirm(&mut app, &preview, &[Agent::Opencode])?;
            assert_eq!(read(tmp.path(), file)?["model"], "cove/reviewer");
            assert_eq!(
                read(tmp.path(), file)?["agent"]["plan"]["model"],
                "cove/reviewer"
            );
        }
    }
    Ok(())
}

#[test]
fn native_opencode_role_replacement_respects_provider_and_custom_roles() -> TestResult {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path();
    let mut app = prepared(home)?;
    let file = ".config/opencode/opencode.json";
    put(
        home,
        file,
        r#"{"provider":{"first":{"options":{"baseURL":"https://api.ai-cove.com/v1"},"models":{"writer":{}}},
        "second":{"options":{"baseURL":"https://api.ai-cove.com/v1"},"models":{"reviewer":{}}},
        "other":{"options":{"baseURL":"https://vendor.example"},"models":{"writer":{}}}},
        "model":"first/writer", "agent":{"plan":{"model":"other/writer"},"architect":{"model":"first/writer"}}}"#,
    )?;
    let view = json!(deleting(&mut app, &["writer"])?);
    let refs = field(&view, "/agents/opencode/references")?
        .as_array()
        .ok_or("refs")?;
    assert_eq!(refs.len(), 2);
    let request = choose(&app, Agent::Opencode)?;
    let ids = request.model_ids.into_iter().take(1).collect();
    let picks = refs
        .iter()
        .map(|r| (r["key"].as_str().unwrap().to_owned(), "reviewer".into()))
        .collect();
    let preview = app.preview_replacing_candidates(request.revision, ids, &picks)?;
    confirm(&mut app, &preview, &[Agent::Opencode])?;
    let config = read(home, file)?;
    assert_eq!(config["model"], "second/reviewer");
    assert_eq!(config["agent"]["architect"]["model"], "second/reviewer");
    assert_eq!(config["agent"]["plan"]["model"], "other/writer");
    assert_eq!(config["provider"]["first"]["models"], json!({}));
    assert_eq!(config["provider"]["other"]["models"], json!({"writer":{}}));
    Ok(())
}

#[test]
fn native_default_matrix_updates_the_same_defaults_used_by_the_client_adapters() -> TestResult {
    for agent in Agent::ALL
        .into_iter()
        .filter(|a| a.available_in_release() && a.allows_default())
    {
        let tmp = tempfile::tempdir()?;
        let home = tmp.path();
        let mut app = prepared(home)?;
        let (api, first, second) = match agent {
            Agent::Claude => ("anthropic", "claude-sonnet-4-5", "claude-opus-4-5"),
            Agent::Codex | Agent::GrokBuild => ("openai_responses", "writer", "reviewer"),
            _ => ("openai_chat", "writer", "reviewer"),
        };
        let models = [first, second]
            .map(|id| {
                Candidate::from_entry(
                    PRESET,
                    id,
                    &json!({"supported_endpoint_types":[api]}),
                    "manual",
                )
            })
            .to_vec();
        app.save_candidates(1, models)?;
        let mut req = choose(&app, agent)?;
        req.default_id = req.model_ids.first().cloned();
        if agent == Agent::Claude {
            req.roles
                .insert("opus".into(), req.model_ids.last().ok_or("role")?.clone());
        }
        install_fixture(&mut app, home, &req, false)?;
        let preview = app
            .preview_default_model(agent, second, None)
            .map_err(|e| format!("{agent:?}: {e}"))?;
        assert_eq!(json!(preview)["previousDefault"], first, "{agent:?}");
        app.apply_default_model(&preview.ticket)?;
        let state = json!(app.refresh());
        let client = state["agents"]
            .as_array()
            .ok_or("agents")?
            .iter()
            .find(|v| v["id"] == agent.id())
            .ok_or("client")?;
        assert_eq!(client["native"]["defaultModel"], second, "{agent:?}");
        assert_eq!(app.state().catalog.models.len(), 2);
        app.shutdown()?;
    }
    Ok(())
}

#[test]
fn interrupted_reference_edits_wait_for_the_affected_client_lock() -> TestResult {
    use super::super::transaction::{Plan, crash_after_first_file};
    let tmp = tempfile::tempdir()?;
    let home = tmp.path();
    let mut app = prepared(home)?;
    let unrelated = app.preview(&choose(&app, Agent::Opencode)?)?;
    let id = app.apply(&unrelated.ticket)?;
    app.shutdown()?;
    let mut app = Manager::new(home.into(), &home.join("data"));
    app.listen("http://127.0.0.1:34910/v1");
    let pi = ".pi/agent/settings.json";
    let mcode = ".minimax/config.yaml";
    put(home, pi, r#"{"defaultModel":"writer"}"#)?;
    put(home, mcode, "defaultModel: custom_provider:mine/writer\n")?;
    let plans = [pi, mcode].map(|file| {
        let path = home.join(file);
        let old = fs::read_to_string(&path).unwrap();
        let next = old.replace("writer", "reviewer");
        Plan::new(path, Some(old.into_bytes()), Some(next.into_bytes()))
    });
    let journal = home.join("data/routing/reference-edits.json");
    crash_after_first_file(&journal, &plans)?;
    let lock = home.join(".minimax/config.yaml.lock");
    fs::create_dir(&lock)?;
    app.recover();
    assert!(journal.is_file() && lock.is_dir());
    let state = json!(app.state());
    assert!(
        state["targets"]
            .as_array()
            .ok_or("targets")?
            .iter()
            .any(|target| target["id"] == id)
    );
    assert!(fs::read_to_string(home.join(mcode))?.contains("mine/writer"));
    fs::remove_dir(lock)?;
    app.rescan();
    assert!(!journal.exists());
    assert!(fs::read_to_string(home.join(mcode))?.contains("mine/reviewer"));
    assert_eq!(read(home, pi)?["defaultModel"], "reviewer");
    Ok(())
}

#[test]
fn replacing_a_reference_rolls_back_all_clients_when_one_is_locked() -> TestResult {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path();
    let mut app = prepared(home)?;
    let settings = ".pi/agent/settings.json";
    let models = ".pi/agent/models.json";
    let minimax = ".minimax/config.yaml";
    put(
        home,
        settings,
        r#"{"defaultProvider":"cove","defaultModel":"writer"}"#,
    )?;
    put(
        home,
        models,
        r#"{"providers":{"cove":{"baseUrl":"https://api.ai-cove.com/v1","models":[{"id":"writer"},{"id":"reviewer"}]}}}"#,
    )?;
    put(
        home,
        minimax,
        "custom_provider:\n  mine:\n    options:\n      baseURL: https://api.ai-cove.com/v1\n    models:\n      writer: {}\n      reviewer: {}\n",
    )?;
    app.auto_connect(false, false);
    let paths = [
        settings,
        models,
        minimax,
        "data/routing/candidates.json",
        "data/routing/targets/pi-native.json",
    ];
    let snapshot = || {
        paths
            .iter()
            .map(|p| fs::read(home.join(p)))
            .collect::<std::io::Result<Vec<_>>>()
    };
    let before = snapshot()?;
    let version = app.registry.find("pi-native").ok_or("Pi")?.version.clone();
    let initial = json!(deleting(&mut app, &["writer"])?);
    let key = field(&initial, "/agents/pi/references/0/key")?
        .as_str()
        .ok_or("ref")?;
    let request = choose(&app, Agent::Pi)?;
    let ids = || request.model_ids.iter().take(1).cloned().collect();
    let edits = [(key.to_owned(), "reviewer".into())].into();
    let preview = app.preview_replacing_candidates(request.revision, ids(), &edits)?;
    let lock = home.join(".minimax/config.yaml.lock");
    fs::create_dir(&lock)?;
    assert!(confirm(&mut app, &preview, &[Agent::Pi, Agent::Mcode]).is_err());
    for (old, new) in before.iter().zip(snapshot()?) {
        assert!(old == &new);
    }
    assert_eq!(
        app.registry.find("pi-native").ok_or("lost route")?.version,
        version
    );
    fs::remove_dir(lock)?;
    let preview = app.preview_replacing_candidates(request.revision, ids(), &edits)?;
    confirm(&mut app, &preview, &[Agent::Pi, Agent::Mcode])?;
    app.shutdown()?;
    assert_eq!(read(home, settings)?["defaultModel"], "reviewer");
    assert_eq!(configured_models(&app, Agent::Pi, false)?, ["reviewer"]);
    assert_eq!(configured_models(&app, Agent::Mcode, false)?, ["reviewer"]);
    Ok(())
}

#[test]
fn one_model_preview_can_repair_a_missing_pi_default_without_deleting_the_candidate() -> TestResult
{
    let tmp = tempfile::tempdir()?;
    let home = tmp.path();
    let mut app = prepared(home)?;
    let file = ".pi/agent/settings.json";
    put(
        home,
        file,
        r#"{"defaultProvider":"cove","defaultModel":"writer"}"#,
    )?;
    put(
        home,
        ".pi/agent/models.json",
        r#"{"providers":{"cove":{"baseUrl":"https://api.ai-cove.com/v1","models":[{"id":"reviewer"}]}}}"#,
    )?;
    let state = json!(app.state());
    let client = state["agents"]
        .as_array()
        .ok_or("apps")?
        .iter()
        .find(|v| v["id"] == "pi")
        .ok_or("pi")?;
    assert_eq!(client["native"]["missingDefault"], true);
    assert_eq!(client["native"]["defaultChoices"], json!(["reviewer"]));
    let initial = app.preview_removing_model(Agent::Pi, "writer", None, &Default::default())?;
    assert!(initial.ticket.is_empty());
    assert!(app.apply_model_removal(&initial.ticket).is_err());
    let key = field(&json!(initial), "/references/0/key")?
        .as_str()
        .ok_or("ref")?
        .to_owned();
    let preview = app.preview_removing_model(
        Agent::Pi,
        "writer",
        None,
        &[(key, "reviewer".to_owned())].into(),
    )?;
    assert_eq!(json!(preview)["entries"], 0);
    assert_eq!(read(home, file)?["defaultModel"], "writer");
    app.apply_model_removal(&preview.ticket)?;
    assert_eq!(read(home, file)?["defaultModel"], "reviewer");
    assert_eq!(app.state().catalog.models.len(), 2);
    Ok(())
}

#[test]
fn shared_pi_reference_and_two_sources_commit_as_one_edit() -> TestResult {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path();
    let mut app = prepared(home)?;
    let file = ".pi/agent/settings.json";
    put(
        home,
        file,
        r#"{"defaultProvider":"cove","defaultModel":"writer"}"#,
    )?;
    put(
        home,
        ".pi/agent/models.json",
        r#"{"providers":{"cove":{"baseUrl":"https://api.ai-cove.com/v1","models":[{"id":"writer"},{"id":"reviewer"}]}}}"#,
    )?;
    app.auto_connect(false, false);
    let request = choose(&app, Agent::Pi)?;
    let manual = app.preview(&request)?;
    app.apply(&manual.ticket)?;
    let view = json!(deleting(&mut app, &["writer"])?);
    let key = field(&view, "/agents/pi/references/0/key")?
        .as_str()
        .ok_or("default")?;
    let preview = app.preview_replacing_candidates(
        request.revision,
        request.model_ids.into_iter().take(1).collect(),
        &[(key.to_owned(), "reviewer".into())].into(),
    )?;
    assert_eq!(json!(preview)["agents"]["pi"]["models"], json!(["writer"]));
    confirm(&mut app, &preview, &[Agent::Pi])?;
    assert_eq!(configured_models(&app, Agent::Pi, true)?, ["reviewer"]);
    assert_eq!(configured_models(&app, Agent::Pi, false)?, ["reviewer"]);
    app.shutdown()?;
    assert_eq!(read(home, file)?["defaultModel"], "reviewer");
    Ok(())
}

#[test]
fn setting_pi_default_previews_the_actual_external_provider_without_exposing_credentials()
-> TestResult {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path();
    let mut app = prepared(home)?;
    let file = ".pi/agent/settings.json";
    put(
        home,
        file,
        r#"{"defaultProvider":"outside","defaultModel":"writer","extra":"private-fixture"}"#,
    )?;
    put(
        home,
        ".pi/agent/models.json",
        r#"{"providers":{"cove":{"baseUrl":"https://api.ai-cove.com/v1","models":[{"id":"writer"}]}}}"#,
    )?;
    let preview = app.preview_default_model(Agent::Pi, "writer", None)?;
    let view = json!(preview);
    assert_eq!(view["previousDefault"], "outside/writer");
    assert!(!view.to_string().contains("private-fixture"));
    assert_eq!(read(home, file)?["defaultProvider"], "outside");
    app.apply_default_model(&preview.ticket)?;
    assert_eq!(read(home, file)?["defaultProvider"], "cove");
    Ok(())
}

#[test]
fn set_default_is_scoped_previewed_and_blocks_stale_or_foreign_models() -> TestResult {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path();
    let mut app = prepared(home)?;
    let file = ".pi/agent/settings.json";
    let original = r#"{"defaultProvider":"cove","defaultModel":"missing","keep":1}"#;
    put(home, file, original)?;
    put(
        home,
        ".pi/agent/models.json",
        r#"{"providers":{"cove":{"baseUrl":"https://api.ai-cove.com/v1","models":[{"id":"writer"}]},"vendor":{"baseUrl":"https://vendor.example","models":[{"id":"unrelated"}]}}}"#,
    )?;
    app.auto_connect(false, false);
    for id in ["reviewer", "missing", "unrelated"] {
        assert!(app.preview_default_model(Agent::Pi, id, None).is_err());
    }
    let preview = app.preview_default_model(Agent::Pi, "writer", None)?;
    assert_eq!(json!(preview)["previousDefault"], "missing");
    assert_eq!(fs::read_to_string(home.join(file))?, original);
    put(home, file, &original.replace("1}", "2}"))?;
    assert!(app.apply_default_model(&preview.ticket).is_err());
    assert_eq!(read(home, file)?["defaultModel"], "missing");
    let preview = app.preview_default_model(Agent::Pi, "writer", None)?;
    app.apply_default_model(&preview.ticket)?;
    assert!(app.apply_default_model(&preview.ticket).is_err());
    assert_eq!(
        read(home, file)?,
        json!({"defaultProvider":"cove","defaultModel":"writer","keep":2})
    );
    let manual = app.preview(&choose(&app, Agent::Opencode)?)?;
    let id = app.apply(&manual.ticket)?;
    let preview = app.preview_default_model(Agent::Opencode, "reviewer", Some(&id))?;
    app.apply_default_model(&preview.ticket)?;
    assert!(
        read(home, ".config/opencode/opencode.json")?["model"]
            .as_str()
            .is_some_and(|m| m.ends_with("/reviewer"))
    );
    assert_eq!(app.state().catalog.models.len(), 2);
    app.shutdown()?;
    assert_eq!(read(home, file)?["defaultModel"], "writer");
    Ok(())
}

#[test]
fn codex_profile_replacement_does_not_rewrite_inherited_vendor_roles() -> TestResult {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path();
    let mut app = prepared(home)?;
    let path = ".codex/config.toml";
    let catalog = crate::catalog::fixed_catalog_path(home);
    put(
        home,
        path,
        &format!(
            "profile='cove'\nmodel_provider='outside'\nreview_model='writer'\nmodel_catalog_json='{}'\n[agents]\ndefault_subagent_model='writer'\n[profiles.cove]\nmodel_provider='here'\nmodel='reviewer'\n[model_providers.here]\nbase_url='https://api.ai-cove.com/v1'\n[model_providers.outside]\nbase_url='https://vendor.example/v1'\n",
            catalog.display()
        ),
    )?;
    put(
        home,
        ".codex/model-catalogs/ai_cove_turbo.json",
        r#"{"models":[{"slug":"writer"},{"slug":"reviewer"}]}"#,
    )?;
    let preview = app.preview_removing_model(Agent::Codex, "writer", None, &Default::default())?;
    let view = json!(preview);
    let picks = view["references"]
        .as_array()
        .ok_or("refs")?
        .iter()
        .map(|r| (r["key"].as_str().unwrap().to_owned(), "reviewer".into()))
        .collect();
    let change = app.preview_removing_model(Agent::Codex, "writer", None, &picks)?;
    app.apply_model_removal(&change.ticket)?;
    let cfg = fs::read_to_string(home.join(path))?.parse::<toml_edit::DocumentMut>()?;
    assert_eq!(cfg["review_model"].as_str(), Some("writer"));
    assert_eq!(
        cfg["agents"]["default_subagent_model"].as_str(),
        Some("writer")
    );
    assert_eq!(
        cfg["profiles"]["cove"]["review_model"].as_str(),
        Some("reviewer")
    );
    assert_eq!(
        cfg["profiles"]["cove"]["agents"]["default_subagent_model"].as_str(),
        Some("reviewer")
    );
    Ok(())
}

#[test]
fn replacing_an_assigned_codex_default_keeps_the_original_provider_default_for_release()
-> TestResult {
    check_codex_assignment_default(true)?;
    check_codex_assignment_default(false)
}

fn check_codex_assignment_default(explicit: bool) -> TestResult {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path();
    let mut app = prepared(home)?;
    let path = ".codex/config.toml";
    put(
        home,
        path,
        "model = 'writer'\nmodel_provider = 'outside'\n[model_providers.outside]\nbase_url = 'https://vendor.example/v1'\n",
    )?;
    let mut rows = app.state().catalog.models;
    for row in &mut rows {
        row.api_format = Some(super::super::ApiFormat::OpenAiResponses);
    }
    app.save_candidates(1, rows)?;
    let mut request = choose(&app, Agent::Codex)?;
    if explicit {
        request.default_id = request.model_ids.first().cloned();
    }
    let p = app.preview(&request)?;
    let id = app.apply(&p.ticket)?;
    let view = json!(deleting(&mut app, &["writer"])?);
    let key = field(&view, "/agents/codex/references/0/key")?
        .as_str()
        .ok_or("ref")?;
    let picks = [(key.to_owned(), "reviewer".to_owned())].into();
    let preview = app.preview_replacing_candidates(
        request.revision,
        request.model_ids.into_iter().take(1).collect(),
        &picks,
    )?;
    assert_eq!(
        json!(preview)["agents"]["codex"]["models"],
        json!(["writer"])
    );
    confirm(&mut app, &preview, &[Agent::Codex])?;
    let model = || -> std::result::Result<String, Box<dyn Error>> {
        Ok(
            fs::read_to_string(home.join(path))?.parse::<toml_edit::DocumentMut>()?["model"]
                .as_str()
                .ok_or("model")?
                .to_owned(),
        )
    };
    assert_eq!(model()?, "reviewer");
    app.release(&id)?;
    assert_eq!(model()?, "writer");
    Ok(())
}

#[test]
fn candidate_removal_groups_shared_pi_file_and_keeps_unchecked_clients() -> TestResult {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path();
    let path = ".pi/agent/models.json";
    let original = json!({"providers":{
        "original":{"baseUrl":"https://api.ai-cove.com/v1","apiKey":"sk-test-native","api":"openai-completions",
            "models":[{"id":"writer"},{"id":"reviewer"},{"id":"untouched","other":true}]},
        "outside":{"baseUrl":"https://other.example/v1","models":[{"id":"writer"}]}}});
    put(home, path, &original.to_string())?;
    let mut app = prepared(home)?;
    app.auto_connect(false, false);
    let pi = app.preview(&choose(&app, Agent::Pi)?)?;
    let assignment = app.apply(&pi.ticket)?;
    let other = app.preview(&choose(&app, Agent::Opencode)?)?;
    let other_id = app.apply(&other.ticket)?;
    let other_file = home.join(".config/opencode/opencode.json");
    let untouched = fs::read(&other_file)?;
    let before = fs::read(home.join(path))?;
    let preview = deleting(&mut app, &["writer", "reviewer"])?;
    let view = json!(preview);
    assert!(!view.to_string().contains("sk-test-native"));
    assert_eq!(
        view["agents"]["pi"]["models"],
        json!(["reviewer", "writer"])
    );
    assert_eq!(view["agents"]["pi"]["client"], true);
    assert_eq!(view["agents"]["pi"]["release"], true);
    assert_eq!(view["agents"]["opencode"]["release"], true);
    assert_eq!(fs::read(home.join(path))?, before);
    assert_eq!(app.state().catalog.models.len(), 2);
    confirm(&mut app, &preview, &[Agent::Pi])?;
    assert!(confirm(&mut app, &preview, &[Agent::Opencode]).is_err());
    assert!(app.state().catalog.models.is_empty());
    assert!(app.registry.find(&assignment).is_none());
    assert!(app.registry.find(&other_id).is_some());
    assert_eq!(fs::read(&other_file)?, untouched);
    app.shutdown()?;
    let mut expected = original;
    expected["providers"]["original"]["models"] = json!([{"id":"untouched","other":true}]);
    assert_eq!(read(home, path)?, expected);
    Ok(())
}

#[test]
fn candidate_removal_protects_references_but_can_sync_other_models_and_clear_only_candidates()
-> TestResult {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path();
    let pi = ".pi/agent/models.json";
    put(
        home,
        pi,
        r#"{"providers":{"cove":{"baseUrl":"https://api.ai-cove.com/v1","models":[{"id":"writer"},{"id":"reviewer"}]}}}"#,
    )?;
    put(
        home,
        ".pi/agent/settings.json",
        r#"{"defaultProvider":"cove","defaultModel":"writer"}"#,
    )?;
    let mut app = prepared(home)?;
    let mut req = choose(&app, Agent::Opencode)?;
    req.roles.insert(
        "plan".into(),
        req.model_ids.last().ok_or("reviewer")?.clone(),
    );
    let op = app.preview(&req)?;
    let assigned = app.apply(&op.ticket)?;
    let preview = deleting(&mut app, &["writer", "reviewer"])?;
    let view = json!(preview);
    assert_eq!(view["agents"]["pi"]["models"], json!(["reviewer"]));
    assert_eq!(view["agents"]["opencode"]["models"], json!(["writer"]));
    assert!(
        view["agents"]["opencode"]["blocked"]["reviewer"]
            .as_str()
            .is_some_and(|s| s.contains("角色"))
    );
    assert!(
        view["agents"]["pi"]["blocked"]["writer"]
            .as_str()
            .is_some_and(|s| s.contains("默认"))
    );
    confirm(&mut app, &preview, &[Agent::Pi, Agent::Opencode])?;
    assert!(app.registry.find(&assigned).is_some());
    assert_eq!(configured_models(&app, Agent::Pi, false)?, ["writer"]);
    assert_eq!(
        configured_models(&app, Agent::Opencode, true)?,
        ["reviewer"]
    );
    assert!(app.state().catalog.models.is_empty());
    app.shutdown()?;
    Ok(())
}

#[test]
fn candidate_removal_rechecks_all_selected_files_and_rejects_unlisted_agents_before_writing()
-> TestResult {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path();
    let mut app = prepared(home)?;
    for agent in [Agent::Pi, Agent::Opencode] {
        let preview = app.preview(&choose(&app, agent)?)?;
        app.apply(&preview.ticket)?;
    }
    let op = home.join(".config/opencode/opencode.json");
    let pi = home.join(".pi/agent/models.json");
    let before = (fs::read(&op)?, fs::read(&pi)?);
    let preview = deleting(&mut app, &["writer"])?;
    assert!(confirm(&mut app, &preview, &[Agent::Codex]).is_err());
    assert!(confirm(&mut app, &preview, &[]).is_err());
    let preview = deleting(&mut app, &["writer"])?;
    put(home, ".pi/agent/settings.json", r#"{"external":true}"#)?;
    assert!(confirm(&mut app, &preview, &[Agent::Pi, Agent::Opencode]).is_err());
    assert_eq!((fs::read(&op)?, fs::read(&pi)?), before);
    assert_eq!(app.state().catalog.models.len(), 2);
    let preview = deleting(&mut app, &["writer"])?;
    let mut catalog = app.state().catalog;
    catalog.models.reverse();
    app.save_candidates(catalog.revision, catalog.models)?;
    assert!(confirm(&mut app, &preview, &[Agent::Opencode]).is_err());
    let preview = deleting(&mut app, &["writer"])?;
    confirm(&mut app, &preview, &[])?;
    assert_eq!(app.state().catalog.models.len(), 1);
    assert_eq!(
        app.state()
            .catalog
            .models
            .first()
            .ok_or("candidate")?
            .raw_model_id,
        "reviewer"
    );
    assert_eq!((fs::read(&op)?, fs::read(&pi)?), before);
    app.shutdown()?;
    Ok(())
}

#[test]
fn candidate_removal_refuses_a_foreign_edit_between_two_writes_to_the_same_file() -> TestResult {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path();
    let file = ".pi/agent/models.json";
    put(
        home,
        file,
        r#"{"providers":{"cove":{"baseUrl":"https://api.ai-cove.com/v1","models":[{"id":"writer"},{"id":"reviewer"}]}}}"#,
    )?;
    let mut app = prepared(home)?;
    let manual = app.preview(&choose(&app, Agent::Pi)?)?;
    app.apply(&manual.ticket)?;
    let preview = deleting(&mut app, &["writer"])?;
    let mut edit = None;
    let result = app.apply_candidate_removal(&preview.ticket, &[Agent::Pi].into(), |_, _| {
        // Another process updates an unrelated field after the manual entry
        // changed but before the same file's original provider can be edited.
        edit = Some((|| -> TestResult {
            let mut json = read(home, file)?;
            json["external"] = json!(true);
            put(home, file, &json.to_string())
        })());
    });
    edit.ok_or("first transaction did not finish")??;
    let err = result.err().ok_or("expected a conflict")?;
    assert!(err.contains("候选未删除") && err.contains("Pi"), "{err}");
    assert_eq!(app.state().catalog.models.len(), 2);
    assert_eq!(read(home, file)?["external"], true);
    assert_eq!(
        configured_models(&app, Agent::Pi, false)?,
        ["writer", "reviewer"]
    );
    assert_eq!(configured_models(&app, Agent::Pi, true)?, ["reviewer"]);
    let retry = deleting(&mut app, &["writer"])?;
    confirm(&mut app, &retry, &[Agent::Pi])?;
    assert_eq!(configured_models(&app, Agent::Pi, false)?, ["reviewer"]);
    assert_eq!(app.state().catalog.models.len(), 1);
    app.shutdown()?;
    assert_eq!(read(home, file)?["external"], true);
    Ok(())
}

#[test]
fn candidate_removal_without_any_eligible_copy_requires_no_client_writes() -> TestResult {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path();
    let mut app = prepared(home)?;
    let path = ".pi/agent/models.json";
    put(
        home,
        path,
        r#"{"providers":{"cove":{"baseUrl":"https://api.ai-cove.com/v1","models":[{"id":"writer"}]},"other":{"baseUrl":"https://example.com/v1","models":[{"id":"reviewer"}]}}}"#,
    )?;
    put(
        home,
        ".pi/agent/settings.json",
        r#"{"defaultProvider":"cove","defaultModel":"writer"}"#,
    )?;
    let file = fs::read(home.join(path))?;
    let other = deleting(&mut app, &["reviewer"])?;
    assert_eq!(json!(other)["agents"], json!({}));
    let preview = deleting(&mut app, &["writer"])?;
    assert_eq!(json!(preview)["agents"]["pi"]["models"], json!([]));
    assert!(confirm(&mut app, &preview, &[Agent::Pi]).is_err());
    let preview = deleting(&mut app, &["writer", "reviewer"])?;
    confirm(&mut app, &preview, &[])?;
    assert!(app.state().catalog.models.is_empty());
    assert_eq!(fs::read(home.join(path))?, file);
    Ok(())
}

#[test]
fn native_pi_removal_survives_restart_without_touching_other_routes_or_credentials() -> TestResult {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path();
    let models = ".pi/agent/models.json";
    let settings = ".pi/agent/settings.json";
    let original = json!({"providers":{
        "cove":{"baseUrl":"https://api.ai-cove.com/v1","apiKey":"sk-native-fixture","api":"openai-completions","models":[
            {"id":"writer","baseUrl":"https://long-api.ai-cove.com/v1","custom":true},
            {"id":"reviewer","other":42}, {"id":"foreign","baseUrl":"https://vendor.example/v1"}]},
        "other":{"baseUrl":"https://vendor.example","models":[{"id":"writer"}]}}});
    put(home, models, &original.to_string())?;
    let defaults = r#"{"defaultProvider":"cove","defaultModel":"reviewer","future":9}"#;
    put(home, settings, defaults)?;
    let mut app = prepared(home)?;
    app.auto_connect(false, false);
    let before = fs::read(home.join(models))?;
    let preview = app.preview_model_removal(Agent::Pi, "writer", None)?;
    assert!(!json!(preview).to_string().contains("sk-native"));
    assert_eq!(fs::read(home.join(models))?, before);
    put(
        home,
        settings,
        r#"{"defaultProvider":"cove","defaultModel":"writer"}"#,
    )?;
    assert!(app.apply_model_removal(&preview.ticket).is_err());
    assert_eq!(fs::read(home.join(models))?, before);
    put(home, settings, defaults)?;
    assert!(app.apply_model_removal(&preview.ticket).is_err());
    for forbidden in ["foreign", "reviewer", "absent"] {
        assert!(
            app.preview_model_removal(Agent::Pi, forbidden, None)
                .is_err()
        );
    }
    let p = app.preview_model_removal(Agent::Pi, "writer", None)?;
    app.apply_model_removal(&p.ticket)?;
    assert!(app.apply_model_removal(&p.ticket).is_err());
    assert_eq!(app.state().catalog.models.len(), 2);
    assert!(app.registry.find("pi-native").is_some());
    assert!(
        field(&json!(app.refresh()), "/problems")?
            .as_object()
            .ok_or("problems")?
            .is_empty()
    );
    app.shutdown()?;
    let mut expected = original;
    expected
        .pointer_mut("/providers/cove/models")
        .ok_or("cove")?
        .as_array_mut()
        .ok_or("models")?
        .remove(0);
    assert_eq!(read(home, models)?, expected);
    assert_eq!(fs::read_to_string(home.join(settings))?, defaults);
    app.listen("http://127.0.0.1:34910/v1");
    app.recover();
    app.auto_connect(false, false);
    assert!(
        app.preview_model_removal(Agent::Pi, "writer", None)
            .is_err()
    );
    app.shutdown()?;
    assert_eq!(read(home, models)?, expected);
    Ok(())
}

#[test]
fn manual_removal_is_scoped_and_last_model_releases_only_this_assignment() -> TestResult {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path();
    let mut app = prepared(home)?;
    let file = ".pi/agent/models.json";
    let existing = json!({"providers":{"old":{"baseUrl":"https://api.ai-cove.com/v1","models":[{"id":"writer"}]}}});
    put(home, file, &existing.to_string())?;
    let p = app.preview(&choose(&app, Agent::Pi)?)?;
    let id = app.apply(&p.ticket)?;
    let before = fs::read(home.join(file))?;
    assert!(
        app.preview_model_removal(Agent::Codex, "writer", Some(&id))
            .is_err()
    );
    let p = app.preview_model_removal(Agent::Pi, "writer", Some(&id))?;
    assert_eq!(field(&json!(p), "/release")?, false);
    assert_eq!(fs::read(home.join(file))?, before);
    app.apply_model_removal(&p.ticket)?;
    assert_eq!(
        field(
            &json!(app.state()),
            "/targets/0/selection/models/0/rawModelId"
        )?,
        "reviewer"
    );
    assert_eq!(
        field(&read(home, file)?, "/providers/old")?,
        field(&existing, "/providers/old")?
    );
    let last = app.preview_model_removal(Agent::Pi, "reviewer", Some(&id))?;
    assert_eq!(field(&json!(last), "/release")?, true);
    put(home, ".pi/agent/settings.json", r#"{"edited":true}"#)?;
    assert!(app.apply_model_removal(&last.ticket).is_err());
    assert!(app.registry.find(&id).is_some());
    let last = app.preview_model_removal(Agent::Pi, "reviewer", Some(&id))?;
    app.apply_model_removal(&last.ticket)?;
    assert!(app.registry.find(&id).is_none());
    assert_eq!(read(home, file)?, existing);
    assert_eq!(app.state().catalog.models.len(), 2);
    Ok(())
}

#[test]
fn defaults_and_role_references_block_both_kinds_of_removal() -> TestResult {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path();
    let mut app = prepared(home)?;
    let path = ".config/opencode/opencode.jsonc";
    let source = r#"{ // preserve
      "provider":{"cove":{"options":{"baseURL":"https://api.ai-cove.com/v1"},"models":{"writer":{},"reviewer":{},"free":{}}}},
      "model":"cove/writer","agent":{"plan":{"model":"cove/reviewer"}}}"#;
    put(home, path, source)?;
    for id in ["writer", "reviewer"] {
        assert!(
            app.preview_model_removal(Agent::Opencode, id, None)
                .is_err()
        );
    }
    let p = app.preview_model_removal(Agent::Opencode, "free", None)?;
    assert_eq!(fs::read_to_string(home.join(path))?, source);
    app.apply_model_removal(&p.ticket)?;
    let updated = fs::read_to_string(home.join(path))?;
    assert!(updated.contains("// preserve") && !updated.contains("free"));
    let mut req = choose(&app, Agent::Opencode)?;
    req.default_id = req.model_ids.first().cloned();
    req.roles
        .insert("plan".into(), req.model_ids.last().ok_or("model")?.clone());
    let p = app.preview(&req)?;
    let id = app.apply(&p.ticket)?;
    for model in ["writer", "reviewer"] {
        assert!(
            app.preview_model_removal(Agent::Opencode, model, Some(&id))
                .is_err()
        );
    }
    app.shutdown()?;
    Ok(())
}

fn configured_models(manager: &Manager, agent: Agent, manual: bool) -> Result<Vec<String>> {
    let state = json!(manager.state());
    if manual {
        return field(&state, "/targets/0/selection/models")?
            .as_array()
            .ok_or("selection")?
            .iter()
            .map(|item| {
                field(item, "/rawModelId")?
                    .as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| "missing model".into())
            })
            .collect();
    }
    let client = field(&state, "/agents")?
        .as_array()
        .and_then(|items| {
            items
                .iter()
                .find(|a| a.get("id").and_then(Value::as_str) == Some(agent.id()))
        })
        .ok_or("agent")?;
    Ok(field(client, "/native/providers")?
        .as_array()
        .ok_or("providers")?
        .iter()
        .filter_map(|p| p.get("models")?.as_array())
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect())
}

fn install_fixture(
    app: &mut Manager,
    home: &Path,
    request: &Request,
    manual: bool,
) -> Result<Option<String>> {
    if manual {
        let p = app.preview(request)?;
        Ok(Some(app.apply(&p.ticket)?))
    } else {
        for file in app.export(request)? {
            let path = Path::new(field(&file, "/path")?.as_str().ok_or("path")?);
            assert!(path.starts_with(home));
            fs::create_dir_all(path.parent().ok_or("parent")?).map_err(|e| e.to_string())?;
            fs::write(
                path,
                field(&file, "/content")?
                    .as_str()
                    .ok_or("content")?
                    .replace("YOUR_API_KEY", "sk-local-fixture"),
            )
            .map_err(|e| e.to_string())?;
        }
        app.auto_connect(false, false);
        Ok(None)
    }
}

fn exercise_removal(agent: Agent, manual: bool) -> TestResult {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path();
    let mut app = prepared(home)?;
    let (api, first, second) = match agent {
        Agent::Claude | Agent::ClaudeDesktop => {
            ("anthropic", "claude-sonnet-4-5", "claude-opus-4-5")
        }
        Agent::Gemini => ("gemini_native", "gemini-2.5-flash", "gemini-2.5-pro"),
        Agent::Codex | Agent::GrokBuild => ("openai_responses", "writer", "reviewer"),
        _ => ("openai_chat", "writer", "reviewer"),
    };
    let rows = [first, second]
        .into_iter()
        .map(|name| {
            Candidate::from_entry(
                PRESET,
                name,
                &json!({"supported_endpoint_types":[api],"context_window":128_000}),
                "manual",
            )
        })
        .collect();
    app.save_candidates(1, rows)?;
    let mut request = choose(&app, agent)?;
    if matches!(
        agent,
        Agent::Codex
            | Agent::Opencode
            | Agent::Pi
            | Agent::Claude
            | Agent::Gemini
            | Agent::Agy
            | Agent::GrokBuild
            | Agent::OpenClaw
            | Agent::Kimi
            | Agent::Qoder
    ) {
        request.default_id = request.model_ids.first().cloned();
    }
    if agent == Agent::Gemini {
        request.model_ids.truncate(1);
    } else if agent == Agent::Claude {
        request.roles.insert(
            "opus".into(),
            request.model_ids.last().ok_or("role")?.clone(),
        );
    }
    let target = install_fixture(&mut app, home, &request, manual)?;
    let current = |manager: &Manager| configured_models(manager, agent, manual);
    let initial = current(&app)?;
    assert!(
        initial.iter().any(|name| name == first),
        "{agent:?} {manual} missing initial model"
    );
    if agent != Agent::Gemini {
        assert!(
            initial.iter().any(|name| name == second),
            "{agent:?} {manual} missing second model"
        );
    }
    if matches!(agent, Agent::Gemini | Agent::Claude) {
        let protected = if agent == Agent::Gemini {
            first
        } else {
            second
        };
        assert!(
            app.preview_model_removal(agent, protected, target.as_deref())
                .is_err()
        );
    } else {
        let preview = app.preview_model_removal(agent, second, target.as_deref())?;
        assert!(!json!(preview).to_string().contains("sk-local-fixture"));
        app.apply_model_removal(&preview.ticket)?;
        let after = current(&app)?;
        assert!(
            !after.iter().any(|name| name == second),
            "{agent:?} {manual} still present"
        );
        assert!(
            after.iter().any(|name| name == first),
            "{agent:?} {manual} removed unrelated"
        );
    }
    assert_eq!(app.state().catalog.models.len(), 2);
    app.shutdown()?;
    if !manual && !matches!(agent, Agent::Gemini | Agent::Claude) {
        assert!(!current(&app)?.iter().any(|name| name == second));
    }
    Ok(())
}

#[test]
fn nineteen_clients_remove_unreferenced_models_and_guard_required_roles() {
    let mut failures = Vec::new();
    for agent in Agent::ALL {
        for manual in [true, false] {
            if let Err(error) = exercise_removal(agent, manual) {
                failures.push(format!("{agent:?} manual={manual} {error}"));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn previously_selected_model_remains_protected_while_a_manual_default_masks_it() -> TestResult {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path();
    let mut app = prepared(home)?;
    put(
        home,
        ".pi/agent/models.json",
        r#"{"providers":{"mine":{"baseUrl":"https://api.ai-cove.com/v1","models":[{"id":"original"},{"id":"spare"}]}}}"#,
    )?;
    put(
        home,
        ".pi/agent/settings.json",
        r#"{"defaultProvider":"mine","defaultModel":"original"}"#,
    )?;
    app.auto_connect(false, false);
    let mut req = choose(&app, Agent::Pi)?;
    req.default_id = req.model_ids.first().cloned();
    let p = app.preview(&req)?;
    app.apply(&p.ticket)?;
    assert!(
        app.preview_model_removal(Agent::Pi, "original", None)
            .is_err()
    );
    let p = app.preview_model_removal(Agent::Pi, "spare", None)?;
    app.apply_model_removal(&p.ticket)?;
    app.shutdown()?;
    assert_eq!(
        field(&read(home, ".pi/agent/settings.json")?, "/defaultModel")?,
        "original"
    );
    assert_eq!(
        field(
            &read(home, ".pi/agent/models.json")?,
            "/providers/mine/models"
        )?,
        &json!([{"id":"original"}])
    );
    Ok(())
}

#[test]
fn minimax_moves_default_and_role_preserving_yaml_and_restores_manual_default() -> TestResult {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path();
    let mut app = prepared(home)?;
    let file = ".minimax/config.yaml";
    let original = r"# keep
defaultModel: 'custom_provider:mine/writer' # primary
roles:
  plan: custom_provider:mine/writer # plan
  build: custom_provider:mine/reviewer
custom_provider:
  mine:
    options:
      baseURL: https://api.ai-cove.com/v1
    models:
      writer: {}
      reviewer: { input: &types [text, image] }
      other: { input: *types }
";
    put(home, file, original)?;
    let request = choose(&app, Agent::Mcode)?;
    let ids = request.model_ids.iter().take(1).cloned().collect();
    let view = json!(deleting(&mut app, &["writer"])?);
    let refs = field(&view, "/agents/mcode/references")?
        .as_array()
        .ok_or("refs")?;
    assert_eq!(refs.len(), 2);
    let picks = refs
        .iter()
        .map(|r| (r["key"].as_str().unwrap().to_owned(), "other".into()))
        .collect();
    let change = app.preview_replacing_candidates(request.revision, ids, &picks)?;
    confirm(&mut app, &change, &[Agent::Mcode])?;
    let expected = original
        .replace("mine/writer", "mine/other")
        .replace("      writer: {}\n", "");
    assert_eq!(fs::read_to_string(home.join(file))?, expected);
    let manual = app.preview(&choose(&app, Agent::Mcode)?)?;
    let id = app.apply(&manual.ticket)?;
    let new_default = app.preview_default_model(Agent::Mcode, "reviewer", Some(&id))?;
    app.apply_default_model(&new_default.ticket)?;
    assert!(fs::read_to_string(home.join(file))?.contains("custom_provider:turbo-"));
    app.release(&id)?;
    assert_eq!(fs::read_to_string(home.join(file))?, expected);
    Ok(())
}

#[test]
fn batch_minimax_preview_removes_only_selected_blocks_after_confirmation() -> TestResult {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path();
    let file = ".minimax/config.yaml";
    let source = r"custom_provider:
  mine:
    api: openai-completions
    options:
      baseURL: 'https://api.ai-cove.com/v1' # keep
      apiKey: sk-fixture-only
    models:
      gpt-6.2-astra:
        input: &types [text, image]
      # keep between models
      untouched: {custom: 1}
      'gpt-6.2-sol':
        input: [text, image]
      last: {} # preserve
future: true
";
    put(home, file, source)?;
    let mut app = prepared(home)?;
    let ids = ["gpt-6.3-astra", "gpt-6.2-sol", "gpt-6.2-astra"];
    let models = ids
        .iter()
        .map(|id| Candidate::from_entry(PRESET, id, &Value::Null, "manual"))
        .collect();
    app.save_candidates(app.state().catalog.revision, models)?;
    app.auto_connect(false, false);
    let before = fs::read(home.join(file))?;
    let preview = deleting(&mut app, &ids)?;
    assert_eq!(
        json!(preview)["agents"]["mcode"]["models"],
        json!(["gpt-6.2-astra", "gpt-6.2-sol"])
    );
    assert_eq!(fs::read(home.join(file))?, before);
    assert_eq!(app.state().catalog.models.len(), 3);
    confirm(&mut app, &preview, &[Agent::Mcode])?;
    assert!(app.state().catalog.models.is_empty());
    app.shutdown()?;
    let expected = source
        .replace(
            "      gpt-6.2-astra:\n        input: &types [text, image]\n",
            "",
        )
        .replace("      'gpt-6.2-sol':\n        input: [text, image]\n", "");
    assert_eq!(fs::read_to_string(home.join(file))?, expected);
    Ok(())
}

#[test]
fn batch_minimax_unrenderable_combination_keeps_other_clients_selectable() -> TestResult {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path();
    let file = ".minimax/config.yaml";
    // Each model can be removed alone. Removing both would orphan the alias.
    let source = r"custom_provider:
  mine:
    api: openai-completions
    options:
      baseURL: https://api.ai-cove.com/v1
    models:
      writer: {input: &types [text]}
      reviewer: {input: &types [text]}
      keep: {input: *types}
";
    put(home, file, source)?;
    put(
        home,
        ".pi/agent/models.json",
        r#"{"providers":{"cove":{"baseUrl":"https://api.ai-cove.com/v1","models":[{"id":"writer"},{"id":"keep"}]}}}"#,
    )?;
    let mut app = prepared(home)?;
    for model in ["writer", "reviewer"] {
        app.preview_model_removal(Agent::Mcode, model, None)?;
    }
    let preview = deleting(&mut app, &["writer", "reviewer"])?;
    let agents = &json!(preview)["agents"];
    assert_eq!(agents["mcode"]["models"], json!([]));
    assert!(agents["mcode"]["issue"].is_string());
    assert_eq!(agents["mcode"]["files"], json!([]));
    assert_eq!(agents["pi"]["models"], json!(["writer"]));
    assert_eq!(fs::read_to_string(home.join(file))?, source);
    assert!(confirm(&mut app, &preview, &[Agent::Mcode]).is_err());
    let preview = deleting(&mut app, &["writer", "reviewer"])?;
    confirm(&mut app, &preview, &[Agent::Pi])?;
    assert_eq!(fs::read_to_string(home.join(file))?, source);
    assert_eq!(configured_models(&app, Agent::Pi, false)?, ["keep"]);
    assert!(app.state().catalog.models.is_empty());
    Ok(())
}

#[test]
fn batch_minimax_can_remove_an_anchor_and_its_last_alias_together() -> TestResult {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path();
    let file = ".minimax/config.yaml";
    let source = "custom_provider:\n  mine:\n    api: openai-completions\n    options:\n      baseURL: https://api.ai-cove.com/v1\n    models: # keep the section\n      writer: {input: &types [text]}\n      reviewer: {input: *types}\n    extra: true\n".replace('\n', "\r\n");
    put(home, file, &source)?;
    let mut app = prepared(home)?;
    let preview = deleting(&mut app, &["writer"])?;
    assert_eq!(json!(preview)["agents"]["mcode"]["models"], json!([]));
    let preview = deleting(&mut app, &["writer", "reviewer"])?;
    assert_eq!(fs::read_to_string(home.join(file))?, source);
    confirm(&mut app, &preview, &[Agent::Mcode])?;
    assert_eq!(
        fs::read_to_string(home.join(file))?,
        source.replace(
            "      writer: {input: &types [text]}\r\n      reviewer: {input: *types}\r\n",
            "      {}\r\n",
        )
    );
    Ok(())
}

#[test]
fn removing_a_minimax_model_keeps_shared_yaml_definitions_roles_and_comments() -> TestResult {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path();
    let mut app = prepared(home)?;
    let file = ".minimax/config.yaml";
    let source = r"defaultModel: custom_provider:mine/main
roles:
  reviewer: custom_provider:mine/review
custom_provider:
  mine:
    api: openai-completions
    options:
      baseURL: 'https://api.ai-cove.com/v1' # keep
      apiKey: sk-fixture-only
    models:
      main: { input: &types [text, image] }
      spare: { input: *types }
      review: { input: *types } # preserve
future: true
";
    put(home, file, source)?;
    app.auto_connect(false, false);
    assert!(
        app.preview_model_removal(Agent::Mcode, "main", None)
            .is_err()
    );
    assert!(
        app.preview_model_removal(Agent::Mcode, "review", None)
            .is_err()
    );
    let p = app.preview_model_removal(Agent::Mcode, "spare", None)?;
    app.apply_model_removal(&p.ticket)?;
    app.shutdown()?;
    assert_eq!(
        fs::read_to_string(home.join(file))?,
        source.replace("      spare: { input: *types }\n", "")
    );
    Ok(())
}

#[test]
fn native_removal_with_an_explicit_key_preserves_auth_and_untouched_client_fields() -> TestResult {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path();
    let file = ".pi/agent/models.json";
    let config = json!({"providers":{"original":{"baseUrl":"https://api.ai-cove.com/v1","apiKey":"sk-original-fixture",
        "models":[{"id":"keep","custom":42},{"id":"remove","baseUrl":"https://long-api.ai-cove.com/v1"}]}}});
    put(home, file, &config.to_string())?;
    let mut app = prepared(home)?;
    app.auto_connect(false, false);
    app.set_key(Some(Agent::Pi), Some("sk-explicit-fixture"))?;
    let p = app.preview_model_removal(Agent::Pi, "remove", None)?;
    app.set_key(Some(Agent::Pi), Some("sk-changed-fixture"))?;
    assert!(app.apply_model_removal(&p.ticket).is_err());
    let p = app.preview_model_removal(Agent::Pi, "remove", None)?;
    app.apply_model_removal(&p.ticket)?;
    let live = read(home, file)?;
    let token = field(&live, "/providers/original/apiKey")?
        .as_str()
        .ok_or("token")?;
    assert!(
        app.registry
            .find("pi-native")
            .ok_or("binding")?
            .accepts(token)
    );
    let receipt = fs::read_to_string(home.join("data/routing/targets/pi-native.json"))?;
    assert!(!receipt.contains("-fixture") && !receipt.contains(token));
    app.shutdown()?;
    let restored = read(home, file)?;
    assert_eq!(
        field(&restored, "/providers/original/apiKey")?,
        "sk-original-fixture"
    );
    assert_eq!(
        field(&restored, "/providers/original/models")?,
        &json!([{"id":"keep","custom":42}])
    );
    Ok(())
}

#[test]
fn only_a_recognized_model_override_can_be_removed_from_an_unrelated_provider() -> TestResult {
    let tmp = tempfile::tempdir()?;
    let home = tmp.path();
    let file = ".pi/agent/models.json";
    let source = json!({"providers":{"other":{"baseUrl":"https://other.example/v1", "models":[
        {"id":"keep"},{"id":"remove","baseUrl":"https://api.ai-cove.com/v1"}]}}});
    put(home, file, &source.to_string())?;
    let mut app = prepared(home)?;
    app.auto_connect(false, false);
    assert!(app.preview_model_removal(Agent::Pi, "keep", None).is_err());
    let p = app.preview_model_removal(Agent::Pi, "remove", None)?;
    app.apply_model_removal(&p.ticket)?;
    assert!(app.registry.find("pi-native").is_none());
    app.shutdown()?;
    assert_eq!(
        read(home, file)?,
        json!({"providers":{"other":{"baseUrl":"https://other.example/v1", "models":[{"id":"keep"}]}}})
    );
    Ok(())
}
