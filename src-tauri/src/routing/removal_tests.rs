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
