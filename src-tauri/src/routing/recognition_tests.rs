use super::*;
use std::path::Path;

fn write(home: &Path, path: &str, contents: &str) -> Result<()> {
    let path = home.join(path);
    fs::create_dir_all(path.parent().ok_or("directory")?).map_err(|e| e.to_string())?;
    fs::write(path, contents).map_err(|e| e.to_string())
}
fn agent<'a>(state: &'a Value, id: &str) -> Result<&'a Value> {
    field(state, "/agents")?
        .as_array()
        .and_then(|apps| apps.iter().find(|a| a["id"] == id))
        .ok_or_else(|| id.to_owned())
}

#[test]
fn client_efforts_keep_declared_levels_defaults_and_endpoints_without_private_data() -> Result<()> {
    let temp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let home = temp.path();
    let catalog = ".codex/model-catalogs/ai_cove_turbo.json";
    let codex = format!(
        "model_provider='cove'\nmodel='main'\nmodel_catalog_json='{}'\n[model_providers.cove]\nbase_url='https://api.ai-cove.com/v1'\n",
        home.join(catalog).display()
    );
    let files = [
        (".codex/config.toml", codex.as_str()),
        (
            catalog,
            r#"{"models":[{"slug":"main","supported_reasoning_levels":[{"effort":"high","description":"private-description"},"low","high","sk-private"],"default_reasoning_level":"low"}]}"#,
        ),
        (
            ".pi/agent/models.json",
            r#"{"providers":{"cove":{"baseUrl":"https://api.ai-cove.com/v1","api":"openai-completions","models":[
            {"id":"kimi-k3.2-flash","reasoning":true},
            {"id":"limited","api":"openai-responses","reasoning":true,"thinkingLevelMap":{"minimal":null,"medium":null,"xhigh":"high","max":"max","unknown":"sk-private"}},
            {"id":"plain","reasoning":false},
            {"id":"foreign","baseUrl":"https://example.org/v1","reasoning":true}
        ]}}}"#,
        ),
        (
            ".minimax/config.yaml",
            "custom_provider:\n  mine:\n    api: openai-completions\n    options: {baseURL: 'https://api.ai-cove.com/v1', apiKey: sk-private}\n    models: {chat: {reasoningLevels: [low, high], defaultReasoningLevel: max}, unknown: {reasoning: true}}\n",
        ),
        (
            ".dsh/profiles/desktop/cordis.patch.yml",
            "- id: llm-pi-ai\n  config:\n    providers:\n      cove:\n        baseURL: https://api.ai-cove.com/v1\n        api: openai-completions\n        models: [{id: deep, reasoningEfforts: {low: low, high: high, max: null, sk-private: high}, defaultReasoningEffort: high}]\n",
        ),
    ];
    for (file, contents) in files {
        write(home, file, contents)?;
    }
    let mut app = Manager::new(home.into(), &home.join("data"));
    app.listen("http://127.0.0.1:44175/v1");
    let state = json!(app.refresh());
    let efforts = |id| -> Result<&Value> {
        field(agent(&state, id)?, "/native/providers/0/reasoningByModel")
    };
    assert_eq!(
        efforts("codex")?,
        &json!({"main":{"reasoningLevels":["high","low"],"reasoning":"low"}})
    );
    assert_eq!(
        efforts("pi")?,
        &json!({
            "kimi-k3.2-flash":{"reasoningLevels":["minimal","low","medium","high"],"reasoning":null},
            "limited":{"reasoningLevels":["low","high","xhigh","max"],"reasoning":null}
        })
    );
    assert_eq!(
        field(
            agent(&state, "pi")?,
            "/native/providers/0/formats/kimi-k3.2-flash"
        )?,
        "openai_chat"
    );
    assert_eq!(
        field(agent(&state, "pi")?, "/native/providers/0/formats/limited")?,
        "openai_responses"
    );
    assert_eq!(
        efforts("mcode")?,
        &json!({"chat":{"reasoningLevels":["low","high"],"reasoning":null}})
    );
    assert_eq!(
        efforts("dsh")?,
        &json!({"deep":{"reasoningLevels":["low","high"],"reasoning":"high"}})
    );
    for secret in ["sk-private", "private-description", "foreign"] {
        assert!(!state.to_string().contains(secret));
    }
    for (file, contents) in files {
        assert_eq!(
            fs::read_to_string(home.join(file)).map_err(|e| e.to_string())?,
            contents
        );
    }
    Ok(())
}

#[test]
fn pi_projects_only_selected_efforts_and_recognizes_them_on_reimport() -> Result<()> {
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let mut app = prepared(tmp.path())?;
    let mut book = app.state().catalog;
    let writer = book.models.first_mut().ok_or("writer")?;
    writer.reasoning_levels = vec!["low".into(), "high".into(), "max".into()];
    app.save_candidates(book.revision, book.models)?;
    let request = choose(&app, Agent::Pi)?;
    let files = app.export(&request)?;
    let models = files
        .iter()
        .find(|f| {
            f["path"]
                .as_str()
                .is_some_and(|p| p.ends_with("models.json"))
        })
        .ok_or("Pi models")?;
    write(
        tmp.path(),
        ".pi/agent/models.json",
        models["content"].as_str().ok_or("Pi config")?,
    )?;
    let state = json!(app.refresh());
    assert_eq!(
        field(
            agent(&state, "pi")?,
            "/native/providers/0/reasoningByModel/writer/reasoningLevels"
        )?,
        &json!(["low", "high", "max"])
    );
    Ok(())
}

#[test]
fn recognizes_selected_model_catalog_and_mixed_routes_without_writing_clients() -> Result<()> {
    let temp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let home = temp.path();
    let codex = format!(
        "model_provider='cove'\nmodel='main'\nmodel_catalog_json='{}'\n[model_providers.cove]\nbase_url='http://127.0.0.1:44175/v1'\nwire_api='responses'\n[model_providers.other]\nbase_url='https://third.example/v1'\n",
        home.join(".codex/model-catalogs/ai_cove_turbo.json")
            .display()
    );
    let pi = r#"{"providers":{
        "a":{"baseUrl":"http://127.0.0.1:44175/v1","apiKey":"!never-execute","api":"openai-completions","models":[{"id":"a1","api":"openai-responses"},{"id":"a2"},{"id":"foreign","baseUrl":"https://example.org/v1"}]},
        "c":{"baseUrl":"https://api.ai-cove.com","api":"anthropic-messages","models":[{"id":"c1"}]},
        "ai-cove":{"baseUrl":"https://api.ai-cove.com.evil.org/v1","models":["spoofed"]}}}"#;
    let agy = r#"{"plugins":{"unchanged":1},"gateway":{"enabled":false,"url":"https://api.ai-cove.com","apiKey":"sk-disabled"},"models":{"list":[{"modelId":"old"}]}}"#;
    let files = [
        (".codex/config.toml", codex.as_str()),
        (
            ".codex/model-catalogs/ai_cove_turbo.json",
            r#"{"models":[{"slug":"main"},{"slug":"second","visibility":"list"},{"slug":"hidden","visibility":"hide"}]}"#,
        ),
        (".pi/agent/models.json", pi),
        (
            ".pi/agent/settings.json",
            r#"{"defaultProvider":"a","defaultModel":"a1"}"#,
        ),
        (".gemini/config/config.json", agy),
        (
            ".minimax/config.yaml",
            "defaultModel: custom_provider:mine/chat\ncustom_provider:\n  mine:\n    api: openai-completions\n    options: { baseURL: 'https://api.ai-cove.com/v1', apiKey: sk-not-returned }\n    models: { chat: {} }\n",
        ),
    ];
    for (name, content) in files {
        write(home, name, content)?;
    }
    let mut manager = Manager::new(home.into(), &home.join("data"));
    manager.listen("http://127.0.0.1:44175/v1");
    let state = json!(manager.refresh());
    let codex = agent(&state, "codex")?;
    assert_eq!(
        field(codex, "/native/providers/0/models")?,
        &json!(["main", "second"])
    );
    assert_eq!(field(codex, "/native/defaultModel")?, "main");
    let pi = &agent(&state, "pi")?["native"];
    assert_eq!(field(pi, "/providers/0/route")?, "turbo");
    assert_eq!(field(pi, "/providers/0/formats/a1")?, "openai_responses");
    assert_eq!(field(pi, "/providers/0/formats/a2")?, "openai_chat");
    assert_eq!(field(pi, "/providers/1/route")?, "direct");
    assert_eq!(field(pi, "/defaultModel")?, "a1");
    let agy = &agent(&state, "agy")?["native"];
    assert_eq!(field(agy, "/officialLogin")?, &json!(true));
    assert_eq!(field(agy, "/providers")?, &json!([]));
    assert_eq!(
        field(agent(&state, "mcode")?, "/native/defaultModel")?,
        "chat"
    );
    for private in [
        "never-execute",
        "sk-not-returned",
        "sk-disabled",
        "spoofed",
        "foreign",
        "third.example",
    ] {
        assert!(!state.to_string().contains(private), "leaked {private}");
    }
    for (name, content) in files {
        assert_eq!(
            fs::read_to_string(home.join(name)).map_err(|e| e.to_string())?,
            content
        );
    }
    Ok(())
}

#[test]
fn codex_catalog_ownership_compares_path_components_and_rejects_other_directories() -> Result<()> {
    let temp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let home = temp.path();
    let mut app = prepared(home)?;
    let mut request = choose(&app, Agent::Codex)?;
    request.model_ids.truncate(1);
    request.default_id = request.model_ids.first().cloned();
    let config = ".codex/config.toml";
    let pointer =
        |relative: &str| format!("model_catalog_json = '{}'\n", home.join(relative).display());
    let external = pointer(".codex/other/ai_cove_turbo.json");
    write(home, config, &external)?;
    assert!(app.preview(&request).is_err_and(|e| e.contains("外部工具")));
    assert_eq!(
        fs::read_to_string(home.join(config)).map_err(|e| e.to_string())?,
        external
    );
    let equivalent = pointer(".codex/./model-catalogs/ai_cove_turbo.json");
    write(home, config, &equivalent)?;
    let preview = app.preview(&request)?;
    app.apply(&preview.ticket)?;
    let active = fs::read_to_string(home.join(config)).map_err(|e| e.to_string())?;
    assert!(active.contains(&equivalent));
    app.shutdown()?;
    Ok(())
}

#[test]
fn codex_addition_keeps_selected_legacy_models_and_default_in_candidate_order() -> Result<()> {
    let temp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let home = temp.path();
    let mut app = prepared(home)?;
    let mut rows = app.state().catalog.models;
    let old = rows.last_mut().ok_or("old model")?;
    old.api_format = Some(super::super::ApiFormat::OpenAiResponses);
    app.save_candidates(1, rows)?;
    let catalog = ".codex/model-catalogs/ai_cove_turbo.json";
    let config = format!(
        "model_provider = 'cove'\nmodel = 'reviewer'\nmodel_catalog_json = '{}'\n[model_providers.cove]\nbase_url = 'http://127.0.0.1:34910/v1'\nwire_api = 'responses'\n",
        home.join(catalog).display()
    );
    let original = json!({"models":[
        {"slug":"unlisted", "visibility":"list", "display_name":"Existing", "extension":true},
        {"slug":"reviewer", "visibility":"list", "context_window":123_456, "display_name":"My default",
            "supported_reasoning_levels":[{"effort":"low", "description":"Fast"}, {"effort":"high", "description":"Deep"}], "default_reasoning_level":"high"},
        {"slug":"writer", "visibility":"hide"},
        {"slug":"hidden", "visibility":"hide"}
    ]});
    write(home, ".codex/config.toml", &config)?;
    write(home, catalog, &original.to_string())?;
    let mut request = choose(&app, Agent::Codex)?;
    request.model_ids.truncate(1);
    request.catalog_options = Some(vec![super::super::adapters::CatalogOption {
        id: request.model_ids.first().ok_or("new model")?.clone(),
        visible: true,
        window: Some(64000),
    }]);
    assert!(
        app.preview(&request).is_err(),
        "replacement must not silently drop a default"
    );
    request.keep_codex_models = true;
    let p = app.preview(&request)?;
    let preview = json!(p);
    assert_eq!(field(&preview, "/selection/models/0/rawModelId")?, "writer");
    assert_eq!(
        field(&preview, "/selection/models/1/rawModelId")?,
        "reviewer"
    );
    assert_eq!(
        field(&preview, "/selection/models/2/rawModelId")?,
        "unlisted"
    );
    assert_eq!(
        field(&preview, "/selection/defaultId")?,
        field(&preview, "/selection/models/1/candidateId")?
    );
    assert_eq!(
        field(&preview, "/selection/models/1/reasoningLevels")?,
        &json!(["low", "high"])
    );
    assert_eq!(field(&preview, "/selection/models/1/reasoning")?, "high");
    assert_eq!(field(&preview, "/changes/added")?, &json!(["writer"]));
    assert_eq!(
        field(&preview, "/changes/retained")?,
        &json!(["reviewer", "unlisted"])
    );
    assert_eq!(
        fs::read_to_string(home.join(catalog)).map_err(|e| e.to_string())?,
        original.to_string()
    );
    let id = app.apply(&p.ticket)?;
    let current: Value = super::super::read_json(&home.join(catalog))?.ok_or("catalog")?;
    assert_eq!(field(&current, "/models/0/slug")?, "writer");
    assert_eq!(field(&current, "/models/1/slug")?, "reviewer");
    let model = |slug: &str| {
        field(&current, "/models")?
            .as_array()
            .and_then(|items| {
                items
                    .iter()
                    .find(|row| row.get("slug").and_then(Value::as_str) == Some(slug))
            })
            .ok_or_else(|| "model".to_owned())
    };
    assert_eq!(field(model("reviewer")?, "/display_name")?, "My default");
    assert_eq!(field(model("reviewer")?, "/context_window")?, 123_456);
    assert_eq!(
        field(model("reviewer")?, "/supported_reasoning_levels")?,
        field(&original, "/models/1/supported_reasoning_levels")?
    );
    assert_eq!(
        field(model("reviewer")?, "/default_reasoning_level")?,
        "high"
    );
    assert_eq!(field(model("reviewer")?, "/priority")?, 1);
    assert_eq!(field(model("unlisted")?, "/extension")?, true);
    assert_eq!(field(model("unlisted")?, "/priority")?, 2);
    assert_eq!(field(model("hidden")?, "/visibility")?, "hide");
    assert_eq!(field(model("writer")?, "/context_window")?, 64000);
    assert_eq!(field(model("writer")?, "/priority")?, 0);
    assert_eq!(app.state().catalog.models.len(), 2);
    app.release(&id)?;
    assert_eq!(
        super::super::read_json::<Value>(&home.join(catalog))?,
        Some(original)
    );
    Ok(())
}

#[test]
fn minimax_keeps_model_anchors_when_redirecting_adding_and_restoring() -> Result<()> {
    let temp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let home = temp.path();
    let file = ".minimax/config.yaml";
    let original = r#"defaultModel: custom_provider:mine/chat
custom_provider:
  mine:
    api: openai-completions
    options: # Keep my options
      baseURL: 'https://api.ai-cove.com/v1'  # Chat
      apiKey: sk-fixture-only
    models:
      chat:
        modalities:
          input: &inputs
            - text
            - image
      vision:
        modalities: {input: *inputs}
  another:
    api: openai-responses
    options:
      baseURL: https://api.ai-cove.com/v1
      apiKey: "sk-fixture-only" # Keep the quotes
    models: { writer: {} }
  unrelated:
    options: {baseURL: 'https://other.example', apiKey: untouched}
    models: { foreign: {input: *inputs} }
other: [one, two] # keep
"#;
    let original = format!("\u{feff}{}", original.replace('\n', "\r\n"));
    write(home, file, &original)?;
    let read = || fs::read_to_string(home.join(file)).map_err(|e| e.to_string());
    let mut app = prepared(home)?;
    app.auto_connect(false, false);
    let local = "http://127.0.0.1:34910/t/mcode-native/v1";
    let redirected = read()?;
    let settings = Agent::Mcode.native_documents(home, true)?;
    let token = field(
        &settings.first().ok_or("config")?.value,
        "/custom_provider/mine/options/apiKey",
    )?
    .as_str()
    .ok_or("local credential")?;
    assert!(token.starts_with(super::super::LOCAL_PREFIX));
    assert_eq!(
        redirected,
        original
            .replace("https://api.ai-cove.com/v1", local)
            .replace("sk-fixture-only", token)
    );
    let state = json!(app.refresh());
    let client = agent(&state, "mcode")?;
    assert_eq!(client["modeProblem"], Value::Null);
    assert_eq!(client["error"], Value::Null);
    assert_eq!(field(client, "/native/defaultModel")?, "chat");
    assert_eq!(field(client, "/native/providers/0/route")?, "turbo");
    assert!(!state.to_string().contains("sk-fixture-only"));

    let preview = app.preview(&choose(&app, Agent::Mcode)?)?;
    let id = app.apply(&preview.ticket)?;
    assert!(read()?.contains("input: &inputs"));
    app.release(&id)?;
    assert_eq!(read()?, redirected);
    app.set_key(Some(Agent::Mcode), Some("sk-changed-fixture"))?;
    let changed = read()?;
    assert!(changed.contains(super::super::LOCAL_PREFIX));
    assert!(changed.contains("# Keep the quotes") && changed.contains("*inputs"));
    assert!(!changed.contains("sk-fixture-only") && !changed.contains("sk-changed-fixture"));
    app.disconnect(Agent::Mcode)?;
    assert_eq!(read()?, original);
    Ok(())
}

#[test]
fn minimax_shared_connection_is_left_intact_and_can_still_export() -> Result<()> {
    let temp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let home = temp.path();
    let file = ".minimax/config.yaml";
    let original = "custom_provider:\n  mine:\n    api: openai-completions\n    options: &shared\n      baseURL: https://api.ai-cove.com/v1\n      apiKey: sk-fixture-only\n      headers: { X-Test: private-value }\n    models: { chat: {} }\nother: *shared\n";
    write(home, file, original)?;
    let mut app = prepared(home)?;
    app.auto_connect(false, false);
    let state = json!(app.refresh());
    let client = agent(&state, "mcode")?;
    assert!(client["modeProblem"].is_string());
    assert_eq!(field(client, "/native/providers/0/route")?, "direct");
    assert!(!state.to_string().contains("sk-fixture-only"));
    let before = app.state().catalog;
    let content = json!(app.export_mcode_models()?).to_string();
    assert!(content.contains("YOUR_API_KEY") && content.contains("chat"));
    assert!(content.contains("http://127.0.0.1:34910/v1"));
    assert!(!content.contains("sk-fixture-only") && !content.contains("private-value"));
    assert_eq!(before, app.refresh().catalog);
    assert!(
        !app.state()
            .catalog
            .models
            .iter()
            .any(|m| m.raw_model_id == "chat")
    );
    app.disconnect(Agent::Mcode)?;
    app.rescan();
    assert!(agent(&json!(app.refresh()), "mcode")?["modeProblem"].is_null());
    assert_eq!(
        fs::read_to_string(home.join(file)).map_err(|e| e.to_string())?,
        original
    );
    Ok(())
}

#[test]
fn recognition_excludes_unrelated_hosts_disabled_profiles_and_local_tokens() -> Result<()> {
    let temp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let home = temp.path();
    let mut app = Manager::new(home.into(), &home.join("data"));
    app.listen("http://127.0.0.1:44175/v1");
    for base in [
        "https://ai-cove.com.evil.org",
        "https://not-ai-cove.com",
        "http://api.ai-cove.com",
        "https://secret@api.ai-cove.com/v1",
        "https://api.ai-cove.com/?key=test",
        "http://127.0.0.1:15721/v1",
        "http://127.0.0.1:44175/t/other/v1",
    ] {
        let doc = json!({"providers":{"ai-cove":{"baseUrl":base,"apiKey":"sk-ignored","models":["other"]}}});
        write(home, ".pi/agent/models.json", &doc.to_string())?;
        let state = json!(app.refresh());
        assert_eq!(
            field(agent(&state, "pi")?, "/native/providers")?,
            &json!([]),
            "{base}"
        );
    }
    Ok(())
}

fn verify_imported_key(manager: &mut Manager) -> Result<()> {
    let state = json!(manager.refresh());
    assert_eq!(agent(&state, "pi")?["keySource"], "agent");
    assert_eq!(agent(&state, "pi")?["keyImported"], true);
    assert_eq!(
        field(agent(&state, "pi")?, "/native/providers/0/route")?,
        "turbo"
    );
    assert_eq!(field(&state, "/globalKey")?, &json!(false));
    assert_eq!(field(&state, "/setupRequired")?, &json!(true));
    assert!(!state.to_string().contains("sk-"));
    assert_eq!(
        manager
            .discover_for(Some(Agent::Pi))?
            .1
            .get("authorization")
            .ok_or("auth header")?,
        "Bearer sk-pi-client-fixture"
    );
    assert!(manager.discover_for(None).is_err());
    Ok(())
}

async fn verify_imported_route(manager: &Manager, token: &str) -> Result<()> {
    let route = manager
        .registry
        .find("pi-native")
        .ok_or("missing native route")?;
    assert!(route.accepts(token) && route.requires_token());
    assert!(!route.accepts("sk-pi-client-fixture"));
    assert_eq!(
        route
            .authorize()
            .await
            .map_err(|()| "imported credential")?
            .get("authorization")
            .ok_or("auth header")?,
        "Bearer sk-pi-client-fixture"
    );
    assert!(!route.accepts("turbo_local_fake"));
    Ok(())
}

#[tokio::test]
async fn auto_connect_migrates_one_scoped_key_preserves_login_and_honors_direct_after_restart()
-> Result<()> {
    let temp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let home = temp.path();
    let data = home.join("data");
    let pi = r#"{"providers":{"mine":{"baseUrl":"https://api.ai-cove.com/v1","api":"openai-responses","apiKey":"sk-pi-client-fixture","models":[{"id":"chat","api":"openai-completions"}]},"keep":{"baseUrl":"https://example.org/v1","apiKey":"sk-unrelated","models":["foreign"]}}}"#;
    let agy = r#"{"plugins":{"myplugin":true}}"#;
    let path = home.join(".pi/agent/models.json");
    write(home, ".pi/agent/models.json", pi)?;
    write(home, ".gemini/config/config.json", agy)?;
    let read = || super::super::read_json::<Value>(&path)?.ok_or_else(|| "missing pi".to_owned());
    let initial = read()?;
    let mut manager = Manager::new(home.into(), &data);
    manager.migrate(PRESET)?;
    manager.listen("http://127.0.0.1:44175/v1");
    manager.auto_connect(false, false);
    verify_imported_key(&mut manager)?;
    let first = read()?;
    assert_eq!(
        field(&first, "/providers/keep")?,
        field(&initial, "/providers/keep")?
    );
    assert_eq!(
        field(&first, "/providers/mine/baseUrl")?,
        "http://127.0.0.1:44175/t/pi-native/v1"
    );
    let first_token = field(&first, "/providers/mine/apiKey")?
        .as_str()
        .ok_or("token")?;
    assert!(first_token.starts_with(super::super::LOCAL_PREFIX));
    verify_imported_route(&manager, first_token).await?;
    manager.set_key(None, Some("sk-global-test"))?;
    assert_eq!(first, read()?);
    manager.set_key(Some(Agent::Pi), Some("sk-pi-replacement"))?;
    let changed = read()?;
    let token = field(&changed, "/providers/mine/apiKey")?
        .as_str()
        .ok_or("token")?;
    assert!(token.starts_with(super::super::LOCAL_PREFIX));
    let route = manager
        .registry
        .find("pi-native")
        .ok_or("missing renewed route")?;
    assert!(route.accepts(token) && route.requires_token());
    assert!(!route.accepts(first_token));
    assert_eq!(
        route
            .authorize()
            .await
            .map_err(|()| "key")?
            .get("authorization")
            .ok_or("auth header")?,
        "Bearer sk-pi-replacement"
    );
    manager.set_key(Some(Agent::Pi), None)?;
    assert!(!route.accepts(token));
    assert_eq!(
        manager
            .discover_for(Some(Agent::Pi))?
            .1
            .get("authorization")
            .ok_or("auth header")?,
        "Bearer sk-global-test"
    );
    for file in ["routing/upstreams.json", "routing/targets/pi-native.json"] {
        let text = fs::read_to_string(data.join(file)).map_err(|e| e.to_string())?;
        assert!(!text.contains("sk-") && !text.contains(super::super::LOCAL_PREFIX));
    }
    manager.shutdown()?;
    assert_eq!(read()?, initial);
    manager.listen("http://127.0.0.1:44175/v1");
    manager.recover();
    manager.auto_connect(false, false);
    assert_eq!(
        agent(&json!(manager.refresh()), "pi")?["keySource"],
        "global"
    );
    manager.disconnect(Agent::Pi)?;
    assert_eq!(read()?, initial);
    let mut next = Manager::new(home.into(), &data);
    next.listen("http://127.0.0.1:44175/v1");
    next.recover();
    next.auto_connect(false, false);
    assert_eq!(initial, read()?);
    assert_eq!(
        field(
            agent(&json!(next.refresh()), "pi")?,
            "/native/providers/0/route"
        )?,
        "direct"
    );
    assert_eq!(
        fs::read_to_string(home.join(".gemini/config/config.json")).map_err(|e| e.to_string())?,
        agy
    );
    Ok(())
}

#[tokio::test]
async fn saved_agent_key_survives_client_reconfiguration_without_using_a_global_key() -> Result<()>
{
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let home = tmp.path();
    let file = ".pi/agent/models.json";
    let original = r#"{"providers":{"mine":{"baseUrl":"https://api.ai-cove.com/v1","apiKey":"sk-pi-client-fixture","models":[{"id":"writer"}]}}}"#;
    write(home, file, original)?;
    let mut app = prepared(home)?;
    app.auto_connect(false, false);
    app.shutdown()?;
    let changed = original.replace("sk-pi-client-fixture", "PROXY_MANAGED");
    assert!(app.set_key(Some(Agent::Pi), Some("PROXY_MANAGED")).is_err());
    assert!(app.set_key(None, Some(" PROXY_MANAGED ")).is_err());
    write(home, file, &changed)?;
    app.listen("http://127.0.0.1:34910/v1");
    app.recover();
    app.auto_connect(false, false);
    let config = super::super::read_json::<Value>(&home.join(file))?.ok_or("config")?;
    let token = field(&config, "/providers/mine/apiKey")?
        .as_str()
        .ok_or("token")?;
    verify_imported_route(&app, token).await?;
    let route = app.registry.find("pi-native").ok_or("route")?;
    assert!(!route.accepts("PROXY_MANAGED"));
    app.set_store_locked(true);
    assert!(route.authorize().await.is_err());
    assert!(!route.accepts(token));
    app.set_store_locked(false);
    app.shutdown()?;
    assert_eq!(
        super::super::read_json::<Value>(&home.join(file))?,
        Some(serde_json::from_str(&changed).map_err(|e| e.to_string())?)
    );
    Ok(())
}

#[test]
fn codex_ignores_unrelated_custom_credentials_and_foreign_proxy_addresses() -> Result<()> {
    for (url, token, extra) in [
        ("http://127.0.0.1:34910/v1", "sk-other-account", ""),
        ("http://127.0.0.1:34911/v1", "PROXY_MANAGED", ""),
        ("https://elsewhere.example/v1", "PROXY_MANAGED", ""),
        (
            "http://127.0.0.1:34910/v1",
            "PROXY_MANAGED",
            "env_key='OTHER_KEY'",
        ),
        (
            "http://127.0.0.1:34910/v1",
            "PROXY_MANAGED",
            "requires_openai_auth=true",
        ),
    ] {
        let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
        let home = tmp.path();
        let mut app = prepared(home)?;
        let config = format!(
            "model_provider='cove'\n[model_providers.cove]\nbase_url='https://api.ai-cove.com/v1'\nexperimental_bearer_token='sk-cove-fixture'\n[model_providers.custom]\nbase_url='{url}'\nwire_api='responses'\nexperimental_bearer_token='{token}'\n{extra}\n"
        );
        write(home, ".codex/config.toml", &config)?;
        let custom = || -> Result<Value> {
            let docs = Agent::Codex.native_documents(home, false)?;
            Ok(field(
                &docs.first().ok_or("config")?.value,
                "/model_providers/custom",
            )?
            .clone())
        };
        let original = custom()?;
        app.auto_connect(true, false);
        assert!(app.native_active(Agent::Codex));
        assert_eq!(custom()?, original);
        app.shutdown()?;
        assert_eq!(custom()?, original);
    }
    Ok(())
}

#[tokio::test]
async fn codex_upgrade_recognizes_key_only_auth_without_modifying_the_login() -> Result<()> {
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let home = tmp.path();
    let endpoint = "http://127.0.0.1:34910/v1";
    let config = "model_provider='custom'\n[model_providers.custom]\nbase_url='http://127.0.0.1:34910/v1'\nwire_api='responses'\nrequires_openai_auth=true\n";
    let auth = r#"{"OPENAI_API_KEY":"sk-codex-fixture"}"#;
    write(home, ".codex/config.toml", config)?;
    write(home, ".codex/auth.json", auth)?;
    let mut app = Manager::new(home.to_owned(), &home.join("data"));
    app.listen(endpoint);
    app.auto_connect(true, false);
    let binding = app
        .registry
        .find(&Agent::Codex.native_id())
        .ok_or("未接管")?;
    assert_eq!(binding.source.owner, Some(Agent::Codex));
    assert_eq!(
        app.registry
            .local_headers(Some(Agent::Codex))
            .await?
            .get("authorization")
            .ok_or("authorization")?,
        "Bearer sk-codex-fixture"
    );
    assert!(app.registry.local_headers(None).await.is_err());
    assert!(!json!(app.state()).to_string().contains("sk-codex-fixture"));
    app.shutdown()?;
    assert_eq!(
        fs::read_to_string(home.join(".codex/auth.json")).map_err(|e| e.to_string())?,
        auth
    );
    Ok(())
}

#[test]
fn codex_key_only_login_requires_an_unambiguous_cove_provider() -> Result<()> {
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let home = tmp.path();
    let config = "model_provider='custom'\n[model_providers.custom]\nbase_url='https://api.ai-cove.com/v1'\nrequires_openai_auth=true\n";
    let key = json!({"OPENAI_API_KEY":"sk-fixture-key"});
    let inspect = |text: &str, auth: &Value| -> Result<bool> {
        write(home, ".codex/config.toml", text)?;
        write(home, ".codex/auth.json", &auth.to_string())?;
        let info = Agent::Codex.inspection(home, "http://127.0.0.1:34910/v1", true)?;
        Ok(!info.keys.is_empty())
    };
    assert!(inspect(
        config,
        &json!({"auth_mode":"apiKey", "OPENAI_API_KEY":"sk-fixture-key"})
    )?);
    for auth in [
        json!({"OPENAI_API_KEY":"sk-fixture-key", "auth_mode":"chatgpt"}),
        json!({"OPENAI_API_KEY":"sk-fixture-key", "auth_mode":null}),
        json!({"OPENAI_API_KEY":"sk-fixture-key", "tokens":{"access_token":"oauth-fixture"}}),
        json!({"OPENAI_API_KEY":"sk-fixture-key", "OPENAI_BASE_URL":"https://example.org/v1"}),
    ] {
        assert!(!inspect(config, &auth)?);
    }
    for example in [
        config.replace("true", "false"),
        config.replace("api.ai-cove.com", "example.org"),
        format!("{config}auth={{command='external'}}\n"),
        format!("cli_auth_credentials_store='keyring'\n{config}"),
        format!(
            "{config}[model_providers.other]\nbase_url='https://example.org/v1'\nrequires_openai_auth=true\n"
        ),
    ] {
        assert!(!inspect(&example, &key)?);
    }
    Ok(())
}

#[tokio::test]
async fn global_and_agent_keys_are_isolated_across_previews_bindings_and_revocation() -> Result<()>
{
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let mut app = prepared(tmp.path())?;
    let pi = choose(&app, Agent::Pi)?;
    let open = choose(&app, Agent::Opencode)?;
    let p = app.preview(&pi)?;
    app.set_key(Some(Agent::Pi), Some("sk-pi-scoped"))?;
    assert!(app.apply(&p.ticket).is_err());
    let p = app.preview(&pi)?;
    let pi_id = app.apply(&p.ticket)?;
    let p = app.preview(&open)?;
    let open_id = app.apply(&p.ticket)?;
    let binding = app.registry.find(&pi_id).ok_or("pi")?;
    assert_eq!(
        binding
            .authorize()
            .await
            .map_err(|()| "auth")?
            .get("authorization")
            .ok_or("auth header")?,
        "Bearer sk-pi-scoped"
    );
    app.set_key(None, Some("sk-new-global"))?;
    assert!(app.registry.find(&open_id).is_none());
    assert!(app.registry.find(&pi_id).is_some());
    let p = app.preview(&open)?;
    app.set_key(Some(Agent::Pi), None)?;
    app.apply(&p.ticket)?;
    assert!(binding.authorize().await.is_err());
    assert_eq!(
        app.registry
            .find(&open_id)
            .ok_or("open")?
            .authorize()
            .await
            .map_err(|()| "auth")?
            .get("authorization")
            .ok_or("auth header")?,
        "Bearer sk-new-global"
    );
    assert_eq!(
        app.discover_for(Some(Agent::Pi))?
            .1
            .get("authorization")
            .ok_or("auth header")?,
        "Bearer sk-new-global"
    );
    app.shutdown()
}

#[test]
fn setup_reuses_one_vault_read_and_keeps_saved_key_after_discovery_failure() -> Result<()> {
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let home = tmp.path();
    let mut app = Manager::new(home.into(), &home.join("data"));
    app.listen("http://127.0.0.1:44175/v1");
    app.set_key(Some(Agent::Codex), Some("sk-selected-fixture"))?;
    // Simulate a previously saved key, without any in-process authorization.
    app.shutdown()?;
    app.listen("http://127.0.0.1:44175/v1");
    assert!(app.setup_discovery(Some(Agent::Pi), None).is_err());
    assert!(app.setup_discovery(None, None).is_err());
    assert!(
        app.setup_discovery(Some(Agent::Codex), Some("unexpected".into()))
            .is_err()
    );
    assert_eq!(app.vault_reads(), 0);
    let (source, headers, seq) = app.setup_discovery(Some(Agent::Codex), None)?;
    assert_eq!(source.owner, None);
    let auth = headers.get("authorization").ok_or("header")?;
    assert!(auth.is_sensitive());
    assert_eq!(auth, "Bearer sk-selected-fixture");
    assert_eq!(app.vault_reads(), 1);
    assert!(
        app.finish_discovery(&source, &seq, Err("offline".into()))
            .is_err()
    );
    let state = json!(app.refresh());
    assert_eq!(field(&state, "/setupRequired")?, false);
    assert_eq!(field(&state, "/globalKey")?, true);
    assert!(!state.to_string().contains("sk-selected-fixture"));
    assert_eq!(app.vault_reads(), 1);
    let (retry, retry_headers, _) = app.discover_for(None)?;
    assert_eq!(retry, source);
    assert_eq!(retry_headers, headers);
    assert_eq!(app.discover_for(Some(Agent::Codex))?.1, headers);
    assert_eq!(app.vault_reads(), 1);
    let (_, manual, _) = app.setup_discovery(None, Some(" sk-manual-fixture ".into()))?;
    assert_eq!(
        manual.get("authorization").ok_or("header")?,
        "Bearer sk-manual-fixture"
    );
    assert_eq!(app.discover_for(None)?.1, manual);
    assert_eq!(app.vault_reads(), 1);
    let saved =
        fs::read_to_string(home.join("data/routing/upstreams.json")).map_err(|e| e.to_string())?;
    assert!(!saved.contains("fixture"));
    Ok(())
}

#[test]
fn repeated_discovery_reuses_only_the_current_scope_and_version() -> Result<()> {
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let home = tmp.path();
    let mut app = Manager::new(home.into(), &home.join("data"));
    app.set_key(None, Some("sk-global-fixture"))?;
    app.set_key(Some(Agent::Pi), Some("sk-pi-fixture"))?;
    let global = app.discover_for(None)?.1;
    let pi = app.discover_for(Some(Agent::Pi))?.1;
    assert_ne!(global, pi);
    assert_eq!(app.vault_reads(), 0);
    app.shutdown()?;
    for _ in 0..3 {
        assert_eq!(app.discover_for(None)?.1, global);
        assert_eq!(app.discover_for(Some(Agent::Codex))?.1, global);
        assert_eq!(app.discover_for(Some(Agent::Pi))?.1, pi);
    }
    assert_eq!(app.vault_reads(), 2);
    let (old, _, seq) = app.discover_for(None)?;
    app.set_key(None, Some("sk-rotated-fixture"))?;
    assert!(
        app.finish_discovery(&old, &seq, Err("stale".into()))
            .is_err()
    );
    let next = app.discover_for(None)?.1;
    assert_ne!(next, global);
    assert_eq!(app.discover_for(Some(Agent::Pi))?.1, pi);
    app.set_key(Some(Agent::Pi), None)?;
    assert_eq!(app.discover_for(Some(Agent::Pi))?.1, next);
    app.set_key(None, None)?;
    assert!(app.discover_for(None).is_err());
    assert!(app.discover_for(Some(Agent::Pi)).is_err());
    assert!(!format!("{app:?}").contains("-fixture"));
    Ok(())
}

#[test]
fn discovery_never_prompts_automatically_for_a_previous_builds_global_key() -> Result<()> {
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let home = tmp.path();
    let mut app = Manager::new(home.into(), &home.join("data"));
    app.set_key(None, Some("saved-global-fixture"))?;
    app.shutdown()?;
    app.set_store_locked(true);
    for _ in 0..2 {
        assert_eq!(
            app.discover_for(None).err().as_deref(),
            Some("GLOBAL_KEY_ACCESS_REQUIRED")
        );
    }
    assert_eq!(app.vault_reads(), 0);
    assert_eq!(
        app.authorize_discovery().err().as_deref(),
        Some("GLOBAL_KEY_ACCESS_REQUIRED")
    );
    assert_eq!(app.vault_reads(), 1);
    assert!(app.discover_for(None).is_err());
    assert_eq!(app.vault_reads(), 1);
    app.set_store_locked(false);
    let (_, headers, _) = app.authorize_discovery()?;
    assert_eq!(
        headers.get("authorization").ok_or("auth")?,
        "Bearer saved-global-fixture"
    );
    assert_eq!(app.discover_for(None)?.1, headers);
    assert_eq!(app.vault_reads(), 2);
    let (_, new_headers, _) = app.setup_discovery(None, Some("new-fixture".into()))?;
    assert_ne!(new_headers, headers);
    assert_eq!(app.discover_for(None)?.1, new_headers);
    assert_eq!(app.vault_reads(), 2);
    Ok(())
}

#[test]
fn discovery_forgets_authorization_after_lock_or_upstream_rejection() -> Result<()> {
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let home = tmp.path();
    let mut app = Manager::new(home.into(), &home.join("data"));
    app.set_key(None, Some("sk-discovery-fixture"))?;
    let headers = app.discover_for(None)?.1;
    app.set_store_locked(true);
    assert!(app.discover_for(None).is_err());
    app.set_store_locked(false);
    let before = app.vault_reads();
    let (source, fresh, seq) = app.discover_for(None)?;
    assert_eq!(fresh, headers);
    assert_eq!(app.vault_reads(), before + 1);
    assert!(
        app.finish_discovery(
            &source,
            &seq,
            Err(super::super::candidates::DiscoveryError::Unauthorized)
        )
        .is_err()
    );
    assert_eq!(app.discover_for(None)?.1, headers);
    assert_eq!(app.discover_for(None)?.1, headers);
    assert_eq!(app.vault_reads(), before + 2);
    Ok(())
}

#[test]
fn first_run_can_copy_a_selected_key_without_sharing_future_edits() -> Result<()> {
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let home = tmp.path();
    let data = home.join("data");
    let mut app = Manager::new(home.into(), &data);
    app.listen("http://127.0.0.1:44175/v1");
    app.set_key(Some(Agent::Pi), Some("sk-a-fixture"))?;
    app.set_key(Some(Agent::Codex), Some("sk-b-fixture"))?;
    assert_eq!(field(&json!(app.state()), "/setupRequired")?, true);
    app.set_store_locked(true);
    assert!(app.use_agent_key_as_global(Agent::Pi).is_err());
    app.set_store_locked(false);
    assert_eq!(field(&json!(app.state()), "/globalKey")?, false);
    app.use_agent_key_as_global(Agent::Codex)?;
    let state = json!(app.state());
    assert_eq!(field(&state, "/globalKey")?, true);
    assert_eq!(field(&state, "/setupRequired")?, false);
    assert_eq!(field(agent(&state, "codex")?, "/keySource")?, "agent");
    assert!(!state.to_string().contains("-fixture"));
    assert!(app.use_agent_key_as_global(Agent::Mcode).is_err());
    app.set_key(Some(Agent::Codex), None)?;
    assert!(app.use_agent_key_as_global(Agent::Codex).is_err());
    assert_eq!(
        app.discover_for(None)?
            .1
            .get("authorization")
            .ok_or("auth header")?,
        "Bearer sk-b-fixture"
    );
    assert_eq!(
        app.discover_for(Some(Agent::Pi))?
            .1
            .get("authorization")
            .ok_or("auth header")?,
        "Bearer sk-a-fixture"
    );
    assert!(
        !fs::read_to_string(data.join("routing/upstreams.json"))
            .map_err(|e| e.to_string())?
            .contains("-fixture")
    );
    Ok(())
}

#[test]
fn first_run_can_skip_setup_and_never_touches_an_official_login() -> Result<()> {
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let home = tmp.path();
    let data = home.join("data");
    let login = r#"{"plugins":{"private":true}}"#;
    write(home, ".gemini/config/config.json", login)?;
    let mut app = Manager::new(home.into(), &data);
    app.listen("http://127.0.0.1:44175/v1");
    app.auto_connect(false, false);
    assert_eq!(json!(app.state()).get("setupRequired"), Some(&json!(true)));
    app.finish_setup()?;
    let mut next = Manager::new(home.into(), &data);
    next.listen("http://127.0.0.1:44175/v1");
    assert_eq!(
        json!(next.refresh()).get("setupRequired"),
        Some(&json!(false))
    );
    assert!(!next.native_active(Agent::Agy));
    assert_eq!(
        fs::read_to_string(home.join(".gemini/config/config.json")).map_err(|e| e.to_string())?,
        login
    );
    assert!(!home.join(".codex").exists());
    Ok(())
}

#[test]
#[ignore = "opt-in read-only native configuration count, no credential or config writes"]
fn inspect_local_cove_models() -> Result<()> {
    let home = std::path::PathBuf::from(
        std::env::var_os("TURBO_INVENTORY_HOME").ok_or("specify a home directory")?,
    );
    if !home.is_absolute() || !home.is_dir() {
        return Err("需要绝对目录".into());
    }
    for app in super::super::adapters::Agent::inventory(&home, None) {
        if app.get("visible") != Some(&json!(true)) || app.get("detected") != Some(&json!(true)) {
            continue;
        }
        let agent =
            serde_json::from_value::<Agent>(field(&app, "/id")?.clone()).map_err(|_| "app id")?;
        let info = agent.inspection(&home, "http://127.0.0.1:44175", false)?;
        let unique = info
            .providers
            .iter()
            .flat_map(|p| p.models.iter())
            .collect::<std::collections::BTreeSet<_>>();
        let local = info
            .providers
            .iter()
            .filter(|p| p.route == Some(super::super::adapters::Route::Turbo))
            .count();
        eprintln!(
            "{}  models={}  protocols={}  direct={}  turbo={}  default={}  native_login={}",
            agent.id(),
            unique.len(),
            info.providers
                .iter()
                .flat_map(|p| p.formats.values())
                .collect::<std::collections::BTreeSet<_>>()
                .len(),
            info.providers.len() - local,
            local,
            info.default_model.is_some(),
            info.official_login
        );
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn dsh_shared_profile_uses_real_sibling_once_and_rejects_links_outside_profiles() -> Result<()> {
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let home = tmp.path();
    let base = home.join(".dsh/profiles");
    let yaml = "- id: llm-pi-ai\n  config:\n    providers:\n      one:\n        apiKeyEnv: ONE\n        baseURL: https://api.ai-cove.com/v1\n        api: openai-responses\n        models: [{ id: writer }]\n      two:\n        apiKeyEnv: TWO\n        baseURL: http://127.0.0.1:44175/v1\n        api: openai-completions\n        models: [{ id: chat }]\n";
    write(home, ".dsh/profiles/desktop/cordis.patch.yml", yaml)?;
    write(
        home,
        ".dsh/.credentials.yaml",
        "version: 1\nrefs: {ONE: sk-first-user, TWO: sk-second-user}\n",
    )?;
    std::os::unix::fs::symlink("desktop", base.join("web")).map_err(|e| e.to_string())?;
    let mut app = Manager::new(home.into(), &home.join("data"));
    app.listen("http://127.0.0.1:44175/v1");
    app.auto_connect(false, false);
    let state = json!(app.refresh());
    let row = agent(&state, "dsh")?;
    assert_eq!(field(row, "/keySource")?, "none");
    assert!(
        field(row, "/keyNotice")?
            .as_str()
            .is_some_and(|s| s.contains("多把"))
    );
    assert!(
        app.native_active(Agent::Dsh),
        "{}",
        field(row, "/modeProblem")?
    );
    assert_eq!(
        field(row, "/native/providers")?.as_array().map(Vec::len),
        Some(2)
    );
    assert!(base.join("web").is_symlink());
    app.shutdown()?;
    let native = Agent::Dsh.inspection(home, "http://127.0.0.1:44175", false)?;
    assert_eq!(
        native
            .providers
            .iter()
            .filter(|p| p.route == Some(super::super::adapters::Route::Direct))
            .count(),
        1
    );
    write(home, "elsewhere/cordis.patch.yml", yaml)?;
    std::os::unix::fs::symlink(home.join("elsewhere"), base.join("acp"))
        .map_err(|e| e.to_string())?;
    assert!(
        Agent::Dsh
            .inspection(home, "http://127.0.0.1:44175", false)
            .is_err()
    );
    Ok(())
}

#[test]
fn explicit_assignment_replaces_native_connection_and_restores_the_original() -> Result<()> {
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let home = tmp.path();
    let path = home.join(".gemini/config/config.json");
    let mut manager = prepared(home)?;
    let original = json!({"gateway":{"enabled":true,"url":"https://api.ai-cove.com","wireProtocol":"openai","apiKey":"sk-previous"},"plugins":{"previous":true},"models":{"defaultModelId":"writer","list":[{"modelId":"writer"}]}});
    super::super::save_json(&path, &original)?;
    manager.auto_connect(false, false);
    let first = manager
        .registry
        .find(&Agent::Agy.native_id())
        .ok_or("native")?;
    let applied = super::super::read_json::<Value>(&path)?.ok_or("config")?;
    let token = field(&applied, "/gateway/apiKey")?
        .as_str()
        .ok_or("token")?;
    assert!(first.accepts(token) && first.requires_token());
    let mut request = choose(&manager, Agent::Agy)?;
    request.model_ids.remove(0);
    request.default_id = request.model_ids.first().cloned();
    let preview = manager.preview(&request)?;
    let id = manager.apply(&preview.ticket)?;
    assert!(!first.accepts(token));
    assert!(!manager.registry.find(&id).ok_or("new binding")?.native);
    assert_eq!(
        json!(manager.refresh())
            .get("targets")
            .and_then(Value::as_array)
            .map(Vec::len),
        Some(1)
    );
    assert_eq!(
        super::super::read_json::<Value>(&path)?
            .ok_or("new config")?
            .pointer("/models/defaultModelId")
            .ok_or("default")?,
        "reviewer"
    );
    manager.disconnect(Agent::Agy)?;
    assert_eq!(super::super::read_json::<Value>(&path)?, Some(original));
    Ok(())
}

#[test]
fn legacy_candidates_migrate_once_without_promoting_credentials() -> Result<()> {
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let home = tmp.path();
    let data = home.join("data");
    let mut manager = Manager::new(home.into(), &data);
    manager.migrate(PRESET)?;
    let rows = vec![
        Candidate::from_entry("legacy", "x", &json!({"display_name":"old"}), "legacy"),
        Candidate::from_entry(PRESET, "x", &json!({"display_name":"edited"}), "manual"),
        Candidate::from_entry("legacy", "y", &json!({"context_window":65536}), "legacy"),
    ];
    manager.save_candidates(0, rows)?;
    manager.migrate(PRESET)?;
    let book = manager.state().catalog;
    assert_eq!(book.models.len(), 2);
    assert_eq!(book.models.first().ok_or("model")?.display_name, "edited");
    assert_eq!(
        book.models.get(1).ok_or("model")?.context_window,
        Some(65536)
    );
    assert!(book.models.iter().all(|m| m.upstream_id == PRESET));
    assert!(data.join("routing/candidates.before-ai-cove.json").exists());
    manager.migrate(PRESET)?;
    assert_eq!(manager.state().catalog, book);
    assert!(manager.discover_for(None).is_err());
    Ok(())
}

#[test]
fn native_recovery_never_restores_an_original_key_under_a_changed_host() -> Result<()> {
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let home = tmp.path();
    let path = home.join(".pi/agent/models.json");
    let initial = json!({"providers":{"sample":{"baseUrl":"https://api.ai-cove.com/v1","apiKey":"sk-original-account","api":"openai-completions","models":[{"id":"chat"}]}}});
    super::super::save_json(&path, &initial)?;
    let mut app = prepared(home)?;
    app.auto_connect(false, false);
    app.set_key(Some(Agent::Pi), Some("sk-test-replacement"))?;
    let active = fs::read_to_string(&path).map_err(|e| e.to_string())?;
    let edited = active.replace(
        "http://127.0.0.1:34910/t/pi-native/v1",
        "https://outside.example/v1",
    );
    assert_ne!(active, edited);
    fs::write(&path, &edited).map_err(|e| e.to_string())?;
    assert!(app.disconnect(Agent::Pi).is_err());
    assert!(app.registry.find("pi-native").is_none());
    assert_eq!(
        fs::read_to_string(&path).map_err(|e| e.to_string())?,
        edited
    );
    assert!(!edited.contains("sk-original-account"));
    fs::write(&path, active).map_err(|e| e.to_string())?;
    app.disconnect(Agent::Pi)?;
    assert_eq!(super::super::read_json::<Value>(&path)?, Some(initial));
    Ok(())
}

#[test]
fn switching_preexisting_pi_loopback_to_direct_restores_only_cove_urls() -> Result<()> {
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let home = tmp.path();
    let path = home.join(".pi/agent/models.json");
    let initial = json!({"providers":{"sample":{"baseUrl":"http://127.0.0.1:34910/v1","apiKey":"!not-run","api":"openai-completions","models":[{"id":"secondary","baseUrl":"http://127.0.0.1:34910/v1"},{"id":"unrelated","baseUrl":"https://outside.example/v1"}]}}});
    super::super::save_json(&path, &initial)?;
    let mut app = prepared(home)?;
    app.auto_connect(false, false);
    assert!(app.native_active(Agent::Pi));
    assert!(!app.has_problems());
    app.disconnect(Agent::Pi)?;
    app.direct_manual_urls(Agent::Pi)?;
    app.rescan();
    let restored = super::super::read_json::<Value>(&path)?.ok_or("config")?;
    assert_eq!(
        field(&restored, "/providers/sample/baseUrl")?,
        "https://api.ai-cove.com/v1"
    );
    assert_eq!(
        field(&restored, "/providers/sample/models/0/baseUrl")?,
        "https://api.ai-cove.com/v1"
    );
    assert_eq!(
        field(&restored, "/providers/sample/models/1/baseUrl")?,
        "https://outside.example/v1"
    );
    assert_eq!(field(&restored, "/providers/sample/apiKey")?, "!not-run");
    Ok(())
}

#[tokio::test]
async fn startup_clients_requests_backups_and_restore_do_not_touch_the_keychain() -> Result<()> {
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let home = tmp.path();
    let mut app = prepared(home)?;
    app.set_key(Some(Agent::Codex), Some("sk-mock-codex"))?;
    app.set_key(Some(Agent::Pi), Some("sk-mock-pi"))?;
    app.shutdown()?;
    app.prepare_credentials(false)?;
    app.listen("http://127.0.0.1:34910/v1");
    let codex = "model_provider='active'\nmodel='writer'\n[model_providers.active]\nbase_url='https://api.ai-cove.com/v1'\nwire_api='responses'\nexperimental_bearer_token='sk-previous-codex'\n";
    let pi = r#"{"providers":{"mine":{"baseUrl":"https://api.ai-cove.com/v1","apiKey":"sk-previous-pi","models":[{"id":"writer"}]}}}"#;
    write(home, ".codex/config.toml", codex)?;
    write(home, ".pi/agent/models.json", pi)?;
    app.auto_connect(true, false);
    let binding = app.codex_binding().ok_or("binding")??;
    for _ in 0..6 {
        let headers = app.registry.local_headers(Some(Agent::Codex)).await?;
        assert_eq!(
            headers.get("authorization").ok_or("auth")?,
            "Bearer sk-mock-codex"
        );
        assert_eq!(headers, binding.authorize().await.map_err(|()| "locked")?);
        let pi_headers = app.registry.local_headers(Some(Agent::Pi)).await?;
        assert_eq!(
            pi_headers.get("authorization").ok_or("auth")?,
            "Bearer sk-mock-pi"
        );
        app.discover_for(None)?;
    }
    app.shutdown()?;
    assert_eq!(app.system_reads(), 0);
    let config = fs::read_to_string(home.join(".codex/config.toml")).map_err(|e| e.to_string())?;
    assert!(config.contains("sk-previous-codex"));
    assert_eq!(
        super::super::read_json::<Value>(&home.join(".pi/agent/models.json"))?,
        Some(serde_json::from_str(pi).map_err(|e| e.to_string())?)
    );
    app.prepare_credentials(false)?;
    assert_eq!(app.system_reads(), 0);
    Ok(())
}

#[tokio::test]
async fn unlock_resumes_only_unchanged_credential_routes() -> Result<()> {
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let home = tmp.path();
    let mut app = prepared(home)?;
    let file = ".pi/agent/models.json";
    write(
        home,
        file,
        r#"{"providers":{"mine":{"baseUrl":"https://api.ai-cove.com/v1","apiKey":"sk-saved-pi","models":[{"id":"writer"}]}}}"#,
    )?;
    app.auto_connect(false, false);
    let route = app.registry.find("pi-native").ok_or("route")?;
    let original = fs::read_to_string(home.join(file)).map_err(|e| e.to_string())?;
    app.set_store_locked(true);
    assert!(route.authorize().await.is_err());
    assert_eq!(app.vault_issue(), Some("invalid"));
    assert!(app.unlock_credentials().is_err());
    app.set_store_locked(false);
    app.unlock_credentials()?;
    assert_eq!(app.vault_issue(), None);
    assert!(route.authorize().await.is_ok());
    app.set_store_locked(true);
    assert!(route.authorize().await.is_err());
    app.set_store_locked(false);
    let external = original.replace("127.0.0.1", "external.example");
    assert_ne!(external, original);
    write(home, file, &external)?;
    app.unlock_credentials()?;
    assert!(route.authorize().await.is_err());
    assert_eq!(
        fs::read_to_string(home.join(file)).map_err(|e| e.to_string())?,
        external
    );
    Ok(())
}

#[tokio::test]
async fn codex_cached_token_survives_turbo_restart_but_not_key_rotation() -> Result<()> {
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let home = tmp.path();
    let data = home.join("data");
    let endpoint = "http://127.0.0.1:44175/v1";
    let id = Agent::Codex.native_id();
    let config = r#"model_provider = "ai-cove"
model = "writer"
[model_providers.ai-cove]
base_url = "http://127.0.0.1:44175/v1"
wire_api = "responses"
env_key = "TEST_CODEX_KEY"
[model_providers.custom]
name = "custom"
base_url = "http://127.0.0.1:44175/v1"
wire_api = "responses"
experimental_bearer_token = "PROXY_MANAGED"
"#;
    write(home, ".codex/config.toml", config)?;
    let read =
        || -> Result<Value> { Ok(Agent::Codex.native_documents(home, false)?.remove(0).value) };
    let original = read()?;
    let mut app = Manager::new(home.into(), &data);
    app.listen(endpoint);
    app.set_key(Some(Agent::Codex), Some("sk-fixture-1"))?;
    app.auto_connect(true, false);
    let client = read()?;
    let cached = field(&client, "/model_providers/custom/experimental_bearer_token")?
        .as_str()
        .ok_or("token")?;
    assert!(cached.starts_with(super::super::LOCAL_PREFIX));
    for clean in [true, false, true] {
        if clean {
            app.shutdown()?;
            assert_eq!(read()?, original);
        }
        drop(app);
        let saved = fs::read_to_string(data.join(format!("routing/targets/{id}.json")))
            .map_err(|e| e.to_string())?;
        assert!(!saved.contains(cached));
        app = Manager::new(home.into(), &data);
        app.prepare_credentials(false)?;
        app.listen(endpoint);
        app.recover();
        app.auto_connect(true, false);
        let route = app.registry.find(&id).ok_or("未恢复 Codex")?;
        assert!(route.accepts(cached), "T3 仍持有重启前的令牌");
        assert!(!route.accepts("PROXY_MANAGED") && !route.accepts("turbo_local_invalid"));
        assert_eq!(
            route
                .authorize()
                .await
                .map_err(|()| "auth")?
                .get("authorization")
                .ok_or("authorization")?,
            "Bearer sk-fixture-1"
        );
    }
    app.set_key(Some(Agent::Codex), Some("sk-fixture-2"))?;
    assert!(!app.registry.find(&id).ok_or("新绑定")?.accepts(cached));
    let rotated = read()?;
    let rotated_token = field(
        &rotated,
        "/model_providers/custom/experimental_bearer_token",
    )?
    .as_str()
    .ok_or("新令牌")?;
    app.shutdown()?;
    write(
        home,
        ".codex/config.toml",
        &config.replace("TEST_CODEX_KEY", "OTHER_CODEX_KEY"),
    )?;
    app.listen(endpoint);
    app.recover();
    app.auto_connect(true, false);
    assert!(
        !app.registry
            .find(&id)
            .ok_or("配置已更新")?
            .accepts(rotated_token)
    );
    app.shutdown()?;
    Ok(())
}

#[test]
fn codex_native_model_change_keeps_the_cached_credential_across_restart() -> Result<()> {
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let home = tmp.path();
    let file = ".codex/config.toml";
    write(
        home,
        file,
        "model_provider='mine'\nmodel='writer'\n[model_providers.mine]\nbase_url='https://api.ai-cove.com/v1'\nwire_api='responses'\n",
    )?;
    let mut app = prepared(home)?;
    app.set_key(Some(Agent::Codex), Some("sk-native-fixture"))?;
    app.auto_connect(false, false);
    let doc = Agent::Codex.native_documents(home, false)?.remove(0);
    let cached = field(
        &doc.value,
        "/model_providers/mine/experimental_bearer_token",
    )?
    .as_str()
    .ok_or("token")?;
    let managed = fs::read_to_string(home.join(file)).map_err(|e| e.to_string())?;
    write(home, file, &managed.replace("writer", "reviewer"))?;
    app.shutdown()?;
    app.listen("http://127.0.0.1:34910/v1");
    app.recover();
    app.auto_connect(false, false);
    let binding = app
        .registry
        .find(&Agent::Codex.native_id())
        .ok_or("binding")?;
    assert!(
        binding.accepts(cached),
        "native model is not an access restriction"
    );
    app.shutdown()
}

#[test]
fn codex_assigned_model_switch_keeps_auth_but_not_foreign_edits() -> Result<()> {
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let home = tmp.path();
    let mut app = prepared(home)?;
    let mut book = app.state().catalog;
    for row in &mut book.models {
        row.api_format = Some(super::super::ApiFormat::OpenAiResponses);
        row.reasoning_levels = vec!["low".into(), "high".into()];
        row.reasoning = Some("high".into());
    }
    app.save_candidates(book.revision, book.models)?;
    let mut request = choose(&app, Agent::Codex)?;
    request.default_id = request.model_ids.first().cloned();
    let preview = app.preview(&request)?;
    let id = app.apply(&preview.ticket)?;
    let original = app.registry.find(&id).ok_or("binding")?;
    let file = ".codex/config.toml";
    let managed = fs::read_to_string(home.join(file)).map_err(|e| e.to_string())?;
    let switched = managed.replace("writer", "reviewer").replace("high", "low");
    assert_ne!(managed, switched);
    write(home, file, &switched)?;
    app.refresh();
    assert_eq!(
        app.registry
            .find(&id)
            .ok_or("Codex switch revoked the binding")?
            .version,
        original.version
    );
    assert!(original.allows("reviewer", super::super::ApiFormat::OpenAiResponses));
    assert!(!original.allows("foreign", super::super::ApiFormat::OpenAiResponses));
    assert_eq!(
        fs::read_to_string(home.join(file)).map_err(|e| e.to_string())?,
        switched
    );
    app.set_key(None, Some("fake-upstream-secret"))?;
    assert_eq!(
        app.registry
            .find(&id)
            .ok_or("same global key revoked the binding")?
            .version,
        original.version
    );
    app.shutdown()?;
    app.listen("http://127.0.0.1:34910/v1");
    app.recover();
    app.resume();
    let current = fs::read_to_string(home.join(file)).map_err(|e| e.to_string())?;
    assert!(app.registry.find(&id).is_some());
    assert!(current.contains("reviewer") && current.contains("low"));
    write(
        home,
        file,
        &current.replace("127.0.0.1", "external.example"),
    )?;
    app.refresh();
    assert!(app.registry.find(&id).is_none());
    Ok(())
}

#[test]
fn codex_rejects_unassigned_defaults_and_changes_of_credential_scope() -> Result<()> {
    for edit in [
        "foreign-model",
        "different-owner",
        "rotated-key",
        "revoked-key",
    ] {
        let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
        let home = tmp.path();
        let mut app = prepared(home)?;
        let mut request = choose(&app, Agent::Codex)?;
        request.model_ids.truncate(1);
        request.default_id = request.model_ids.first().cloned();
        let preview = app.preview(&request)?;
        let id = app.apply(&preview.ticket)?;
        let binding = app.registry.find(&id).ok_or("binding")?;
        match edit {
            "foreign-model" => {
                let path = ".codex/config.toml";
                let config = fs::read_to_string(home.join(path)).map_err(|e| e.to_string())?;
                write(home, path, &config.replace("writer", "foreign"))?;
            }
            "different-owner" => app.set_key(Some(Agent::Codex), Some("fake-upstream-secret"))?,
            "rotated-key" => app.set_key(None, Some("replacement-fixture"))?,
            _ => app.set_key(None, None)?,
        }
        app.refresh();
        app.rescan();
        assert!(app.registry.find(&id).is_none(), "{edit}");
        assert!(
            !binding.allows("writer", super::super::ApiFormat::OpenAiResponses),
            "{edit}"
        );
    }
    Ok(())
}

#[test]
fn stale_codex_receipt_preserves_external_custom_and_recovers_only_complete_pairs() -> Result<()> {
    let original = r#"model_provider = "ai-cove"
model = "writer"
[model_providers.ai-cove]
base_url = "http://127.0.0.1:44175/v1"
wire_api = "responses"
env_key = "TEST_CODEX_KEY"
[model_providers.custom]
name = "custom"
base_url = "http://127.0.0.1:44175/v1"
wire_api = "responses"
experimental_bearer_token = "PROXY_MANAGED"
"#;
    let (active, custom) = original
        .split_once("[model_providers.custom]")
        .ok_or("fixture")?;
    let external = custom.replace(":44175/", ":15721/");
    for scenario in [
        "returned",
        "still-managed",
        "partial-custom",
        "partial-active",
        "changed-auth",
    ] {
        let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
        let home = tmp.path();
        let data = home.join("data");
        let path = ".codex/config.toml";
        let endpoint = "http://127.0.0.1:44175/v1";
        write(home, path, original)?;
        let mut first = Manager::new(home.into(), &data);
        first.listen(endpoint);
        first.set_key(Some(Agent::Codex), Some("sk-fixture"))?;
        first.auto_connect(true, false);
        let id = Agent::Codex.native_id();
        let target = data.join(format!("routing/targets/{id}.json"));
        let mut receipt: Value = super::super::read_json(&target)?.ok_or("receipt")?;
        receipt
            .as_object_mut()
            .ok_or("object")?
            .remove("codexToken");
        super::super::save_json(&target, &receipt)?;
        drop(first);
        let managed = fs::read_to_string(home.join(path)).map_err(|e| e.to_string())?;
        let (current, previous) = managed
            .split_once("[model_providers.custom]")
            .ok_or("custom")?;
        let expected = format!("{active}[model_providers.custom]{external}");
        let config = match scenario {
            "returned" => expected,
            "still-managed" => format!("{current}[model_providers.custom]{external}"),
            "partial-custom" => format!(
                "{active}[model_providers.custom]{}",
                previous.replace(&format!(":44175/t/{id}/"), ":15721/")
            ),
            "partial-active" => format!(
                "{}[model_providers.custom]{external}",
                current.replace(&format!(":44175/t/{id}/"), ":44175/")
            ),
            _ => expected.replace("TEST_CODEX_KEY", "OTHER_KEY"),
        };
        write(home, path, &config)?;
        let mut next = Manager::new(home.into(), &data);
        next.prepare_credentials(false)?;
        next.listen(endpoint);
        next.recover();
        next.auto_connect(true, false);
        let state = json!(next.refresh());
        let row = agent(&state, "codex")?;
        let read = || fs::read_to_string(home.join(path)).map_err(|e| e.to_string());
        if matches!(scenario, "returned" | "still-managed") {
            assert!(
                row["modeProblem"].is_null(),
                "{scenario} {}",
                row["modeProblem"]
            );
            assert!(next.registry.find(&id).is_some());
            assert!(read()?.contains(&format!(":44175/t/{id}/v1")));
            assert!(read()?.ends_with(&external));
            next.shutdown()?;
            assert!(read()?.ends_with(&external));
            assert!(!read()?.contains("turbo_local_"));
        } else {
            assert!(row["modeProblem"].is_string(), "{scenario}");
            assert!(next.registry.find(&id).is_none());
            assert_eq!(read()?, config);
        }
    }
    Ok(())
}
