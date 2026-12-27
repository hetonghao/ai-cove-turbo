//! CC Switch v4.0.63 regression cases with Turbo's preview/apply/release boundary.
//! MIT © 2025 Jason Young. See third_party/cc-switch/sources.json for source paths.
use super::*;
use std::error::Error;
use std::path::PathBuf;
use tempfile::{TempDir, tempdir};

type TestResult = std::result::Result<(), Box<dyn Error>>;

fn fixture(subdir: &str) -> std::result::Result<(TempDir, Manager, PathBuf), Box<dyn Error>> {
    let temp = tempdir()?;
    let app = prepared(temp.path())?;
    let dir = temp.path().join(subdir);
    fs::create_dir_all(&dir)?;
    Ok((temp, app, dir))
}

#[test]
fn plan_writes_nothing_and_refuses_broken_files() -> TestResult {
    let (_tmp, mut app, dir) = fixture(".pi/agent")?;
    let path = dir.join("models.json");
    fs::write(&path, "{ broken")?;
    let before = fs::metadata(&path)?.modified()?;
    assert!(app.preview(&choose(&app, Agent::Pi)?).is_err());
    assert_eq!(fs::read_to_string(&path)?, "{ broken");
    assert_eq!(fs::metadata(&path)?.modified()?, before);
    assert_eq!(fs::read_dir(&dir)?.count(), 1);
    Ok(())
}

#[test]
fn stale_models_revision_does_not_overwrite_an_external_edit() -> TestResult {
    let (_tmp, mut app, dir) = fixture(".pi/agent")?;
    let path = dir.join("models.json");
    fs::write(&path, r#"{"providers":{"external":{"models":[]}}}"#)?;
    let preview = app.preview(&choose(&app, Agent::Pi)?)?;
    let external = r#"{"providers":{"external":{"models":[]},"pi-added":{"models":[]}}}"#;
    fs::write(&path, external)?;
    assert!(app.apply(&preview.ticket).is_err());
    assert_eq!(fs::read_to_string(&path)?, external);
    Ok(())
}

#[test]
fn provider_membership_never_changes_pi_auth_or_defaults() -> TestResult {
    let (_tmp, mut app, dir) = fixture(".pi/agent")?;
    let auth_path = dir.join("auth.json");
    let settings_path = dir.join("settings.json");
    let auth_contents = br#"{
        "anthropic": {"type":"oauth","refresh":"native-secret"},
        "openai": {"type":"api_key","key":"native-api-key"}
    }"#;
    let settings_contents = br#"{"defaultProvider":"anthropic","defaultModel":"claude-opus-4-6"}"#;
    fs::write(&auth_path, auth_contents)?;
    fs::write(&settings_path, settings_contents)?;
    let models_path = dir.join("models.json");
    let original = json!({"providers":{"anthropic":{"futureField":{"keep":true}}}});
    fs::write(&models_path, original.to_string())?;
    let p = app.preview(&choose(&app, Agent::Pi)?)?;
    let id = app.apply(&p.ticket)?;
    assert_eq!(fs::read(&settings_path)?, settings_contents);
    app.release(&id)?;
    assert_eq!(fs::read(&auth_path)?, auth_contents);
    assert_eq!(fs::read(&settings_path)?, settings_contents);
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(models_path)?)?,
        original
    );
    Ok(())
}

#[test]
fn native_provider_write_and_remove_preserve_other_declarations() -> TestResult {
    let (_tmp, mut app, dir) = fixture(".config/opencode")?;
    let path = dir.join("opencode.json");
    let original = json!({
        "model": "shared/model",
        "provider": {"shared": {"npm": "@ai-sdk/anthropic"}, "legacy": {"npm": "@ai-sdk/openai"}},
        "providers": {"shared": {}, "builtin": {"body": {"metadata": {"keep": true}}}},
        "mcp": {"servers": {"example": {"type": "remote", "url": "https://mcp.example"}}},
        "plugins": [{"package": "example", "options": {"keep": true}}]
    });
    fs::write(&path, original.to_string())?;
    let mut r = choose(&app, Agent::Opencode)?;
    r.dialect = super::super::adapters::Dialect::Auto;
    assert!(app.preview(&r).is_err());
    r.dialect = super::super::adapters::Dialect::V2;
    let p = app.preview(&r)?;
    let id = app.apply(&p.ticket)?;
    let installed: Value = serde_json::from_slice(&fs::read(&path)?)?;
    assert_eq!(
        installed["providers"]["shared"],
        original["providers"]["shared"]
    );
    assert_eq!(
        installed["providers"].as_object().map(serde_json::Map::len),
        Some(3)
    );
    app.release(&id)?;
    assert_eq!(serde_json::from_slice::<Value>(&fs::read(path)?)?, original);
    Ok(())
}

#[test]
fn opencode_jsonc_provider_and_mcp_workflows_preserve_comments() -> TestResult {
    let (_tmp, mut app, dir) = fixture(".config/opencode")?;
    let path = dir.join("opencode.jsonc");
    let source = r#"{
  /* 用户配置 */
  "model": "keep-this", // 默认模型
  "provider": {"opencode-go": {"options": {"apiKey": "old"}}},
  "mcp": {"existing": {"type": "local", "command": ["npx", "old"], "enabled": true}},
}"#;
    fs::write(&path, source)?;
    let p = app.preview(&choose(&app, Agent::Opencode)?)?;
    let id = app.apply(&p.ticket)?;
    app.release(&id)?;
    let restored = fs::read_to_string(path)?;
    for part in [
        "/* 用户配置 */",
        "// 默认模型",
        "keep-this",
        "opencode-go",
        "\"npx\", \"old\"",
    ] {
        assert!(restored.contains(part));
    }
    Ok(())
}

#[test]
fn a_table_with_its_own_credentials_gets_no_key() -> TestResult {
    for extra in [
        "env_key = \"RELAY_KEY\"",
        "http_headers = { Authorization = \"Bearer x\" }",
    ] {
        let (_tmp, mut app, dir) = fixture(".codex")?;
        let config = format!(
            "model_provider = \"relay\"\n[model_providers.relay]\nname = \"R\"\nbase_url = \"https://r.example\"\n{extra}\n"
        );
        let path = dir.join("config.toml");
        fs::write(&path, &config)?;
        let mut req = choose(&app, Agent::Codex)?;
        req.model_ids.truncate(1);
        req.default_id = req.model_ids.first().cloned();
        let p = app.preview(&req)?;
        let id = app.apply(&p.ticket)?;
        let active = fs::read_to_string(&path)?.parse::<toml_edit::DocumentMut>()?;
        let provider = &active["model_providers"]["relay"];
        assert!(provider.get("experimental_bearer_token").is_none());
        assert!(active.to_string().contains(extra));
        app.release(&id)?;
        assert!(fs::read_to_string(path)?.contains(extra));
    }
    Ok(())
}

fn gemini_request(app: &mut Manager) -> Result<Request> {
    let model = Candidate::from_entry(
        PRESET,
        "gemini-b",
        &json!({"supported_endpoint_types":["gemini"]}),
        "manual",
    );
    app.save_candidates(1, vec![model.clone()])?;
    let mut req = choose(app, Agent::Gemini)?;
    req.default_id = Some(model.candidate_id);
    Ok(req)
}

#[test]
fn a_broken_file_stops_the_whole_operation_up_front() -> TestResult {
    let (_tmp, mut app, dir) = fixture(".gemini")?;
    fs::write(dir.join(".env"), "# keep\n")?;
    fs::write(dir.join("settings.json"), "{ broken")?;
    let req = gemini_request(&mut app)?;
    assert!(app.preview(&req).is_err());
    assert_eq!(fs::read_to_string(dir.join(".env"))?, "# keep\n");
    assert_eq!(fs::read_to_string(dir.join("settings.json"))?, "{ broken");
    assert!(app.state().targets.is_empty());
    Ok(())
}

#[test]
fn settings_switch_touches_only_the_two_key_paths() -> TestResult {
    let (_tmp, mut app, dir) = fixture(".gemini")?;
    let path = dir.join("settings.json");
    let original = json!({"model":{"name":"gemini-a","compressionThreshold":0.5},"security":{"auth":{"selectedType":"oauth-personal","useExternal":true}},"mcpServers":{"x":{"command":"y"}}});
    fs::write(&path, original.to_string())?;
    let req = gemini_request(&mut app)?;
    let p = app.preview(&req)?;
    let id = app.apply(&p.ticket)?;
    let mut expected = original.clone();
    expected["model"]["name"] = json!("gemini-b");
    expected["security"]["auth"]["selectedType"] = json!("gemini-api-key");
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(&path)?)?,
        expected
    );
    app.release(&id)?;
    assert_eq!(serde_json::from_slice::<Value>(&fs::read(path)?)?, original);
    Ok(())
}

#[test]
fn route_patch_preserves_codex_owned_and_user_mcp_servers() -> TestResult {
    let live = r#"
model = "gpt-5"

[mcp_servers.node_repl]
command = "C:/current-runtime/node_repl.exe"

[mcp_servers.computer-use]
type = "stdio"
command = "./Codex Computer Use.app/Contents/SharedSupport/SkyComputerUseClient.app/Contents/MacOS/SkyComputerUseClient"
args = ["mcp"]
cwd = "."
enabled = false

[mcp_servers.keep]
command = "keep"
"#;
    let (_tmp, mut app, dir) = fixture(".codex")?;
    let path = dir.join("config.toml");
    fs::write(&path, live)?;
    let mut req = choose(&app, Agent::Codex)?;
    req.model_ids.truncate(1);
    req.default_id = req.model_ids.first().cloned();
    let p = app.preview(&req)?;
    let id = app.apply(&p.ticket)?;
    let servers = live
        .split_once("[mcp_servers")
        .ok_or("missing MCP servers")?
        .1;
    assert!(fs::read_to_string(&path)?.contains(servers));
    app.release(&id)?;
    assert!(fs::read_to_string(path)?.contains(servers));
    Ok(())
}

#[test]
fn invalid_native_model_limit_is_rejected_before_writing() -> TestResult {
    let (_tmp, mut app, dir) = fixture(".config/opencode")?;
    let mut models = app.state().catalog.models;
    models[0].context_window = Some(9_007_199_254_740_992);
    app.save_candidates(1, models)?;
    let mut req = choose(&app, Agent::Opencode)?;
    req.dialect = super::super::adapters::Dialect::V2;
    assert!(app.export(&req).is_err());
    assert!(!dir.join("opencode.json").exists());
    Ok(())
}

#[test]
fn release_preserves_comments_added_to_a_new_environment_file() -> TestResult {
    for exit in [false, true] {
        let (_tmp, mut app, dir) = fixture(".gemini")?;
        let p = gemini_request(&mut app)?;
        let p = app.preview(&p)?;
        let id = app.apply(&p.ticket)?;
        let path = dir.join(".env");
        let original = fs::read_to_string(&path)?;
        fs::write(&path, format!("{original}# written by the user\n"))?;
        if exit {
            app.shutdown()?;
        } else {
            app.release(&id)?;
        }
        assert_eq!(fs::read_to_string(path)?.trim(), "# written by the user");
    }
    Ok(())
}

#[test]
fn pi_release_retains_per_model_extensions_without_a_loopback_address() -> TestResult {
    for exit in [false, true] {
        let (_tmp, mut app, dir) = fixture(".pi/agent")?;
        let p = app.preview(&choose(&app, Agent::Pi)?)?;
        let id = app.apply(&p.ticket)?;
        let path = dir.join("models.json");
        let mut doc: Value = serde_json::from_slice(&fs::read(&path)?)?;
        let provider = doc["providers"]
            .as_object_mut()
            .and_then(|p| p.values_mut().next())
            .ok_or("missing provider")?;
        provider["models"][0]["maxTokens"] = json!(2048);
        provider["models"]
            .as_array_mut()
            .ok_or("models")?
            .push(json!({"id":"personal","extension":true}));
        fs::write(&path, doc.to_string())?;
        if exit {
            app.shutdown()?;
        } else {
            app.release(&id)?;
        }
        let restored = fs::read_to_string(path)?;
        assert!(
            !restored.contains("127.0.0.1")
                && !restored.contains("turbo_local_")
                && !restored.contains("reviewer")
        );
        assert!(
            restored.contains("2048")
                && restored.contains("personal")
                && restored.contains("writer")
        );
    }
    Ok(())
}

#[test]
fn gemini_interrupted_write_preserves_external_changes() -> TestResult {
    use super::super::transaction::{Plan, crash_after_first_file};
    for blocked in [false, true] {
        let (tmp, mut app, dir) = fixture(".gemini")?;
        let req = gemini_request(&mut app)?;
        let p = app.preview(&req)?;
        let id = app.apply(&p.ticket)?;
        let data = tmp.path().join("data/routing");
        let receipt = data.join(format!("targets/{id}.json"));
        let intent = data.join(format!("intent/{id}.json"));
        let journal = data.join(format!("pending/{id}.json"));
        let env = dir.join(".env");
        let settings = dir.join("settings.json");
        let mut plans = vec![];
        fs::copy(&receipt, &intent)?;
        for path in [&env, &settings, &receipt] {
            plans.push(Plan::new(path.clone(), None, Some(fs::read(path)?)));
            fs::remove_file(path)?;
        }
        drop(app);
        crash_after_first_file(&journal, &plans)?;
        fs::write(&settings, "{\"user\":true}")?;
        let original = fs::read(&env)?;
        if blocked {
            fs::remove_file(&env)?;
            fs::create_dir(&env)?;
        }
        let mut new = Manager::new(tmp.path().to_owned(), &tmp.path().join("data"));
        new.listen("http://127.0.0.1:34910/v1");
        new.recover();
        assert!(new.registry.find(&id).is_none());
        if blocked {
            assert!(new.shutdown().is_err());
            assert!(journal.exists() && intent.exists());
            fs::remove_dir(&env)?;
            fs::write(&env, &original)?;
            new.retry(&id)?;
        }
        assert!(
            !env.exists(),
            "a partially published local credential was left in place"
        );
        assert_eq!(fs::read_to_string(settings)?, "{\"user\":true}");
        assert!(!receipt.exists() && !journal.exists() && !intent.exists());
        assert!(new.state().targets.is_empty());
        new.shutdown()?;
    }
    Ok(())
}
