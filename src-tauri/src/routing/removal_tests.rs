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
