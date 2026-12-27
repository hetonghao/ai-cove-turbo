//! Exercise the public routing commands with an isolated home and a fake Vault.
use super::*;
use crate::routing::{ApiFormat, LOCAL_PREFIX};
use std::path::Path;

fn write(home: &Path, name: &str, content: &str) -> Result<()> {
    let path = home.join(name);
    fs::create_dir_all(path.parent().ok_or("parent")?).map_err(|e| e.to_string())?;
    fs::write(path, content).map_err(|e| e.to_string())
}

fn test_request(app: &Manager, agent: Agent, format: ApiFormat) -> Result<Request> {
    let mut request = choose(app, agent)?;
    let catalog = app.state().catalog;
    let model = catalog
        .models
        .iter()
        .find(|m| m.api_format == Some(format))
        .ok_or("model")?;
    request.model_ids = vec![model.candidate_id.clone()];
    if matches!(
        agent,
        Agent::Codex
            | Agent::Opencode
            | Agent::Claude
            | Agent::Gemini
            | Agent::Agy
            | Agent::GrokBuild
            | Agent::Kimi
            | Agent::Qoder
            | Agent::OpenClaw
            | Agent::Pi
    ) {
        request.default_id = Some(model.candidate_id.clone());
    }
    Ok(request)
}
fn fixture(home: &Path) -> Result<Manager> {
    let mut app = prepared(home)?;
    let models=[("writer","openai_responses"),("reviewer","openai_chat"),("claude-sonnet-4-5","anthropic"),("gemini-2.5-flash","gemini_native")].into_iter().map(|(id,api)|Candidate::from_entry(PRESET,id,&json!({"context_window":128000,"supported_endpoint_types":[api],"input_modalities":["text","image"]}),"manual")).collect();
    app.save_candidates(1, models)?;
    Ok(app)
}

#[test]
fn all_nineteen_clients_export_apply_resume_and_release_native_models() -> Result<()> {
    use ApiFormat::{Anthropic as A, GeminiNative as G, OpenAiChat as C, OpenAiResponses as R};
    let matrix: &[(Agent, &[ApiFormat], &str)] = &[
        (Agent::Claude, &[A], "ANTHROPIC_BASE_URL"),
        (Agent::ClaudeDesktop, &[A], "inferenceGatewayBaseUrl"),
        (Agent::Codex, &[R], "model_providers"),
        (Agent::Gemini, &[G], "GOOGLE_GEMINI_BASE_URL"),
        (Agent::GrokBuild, &[R], "api_backend"),
        (Agent::Opencode, &[R, C, A, G], "@ai-sdk"),
        (Agent::OpenClaw, &[R, C, A, G], "providers"),
        (Agent::Hermes, &[R, C, A], "custom_providers"),
        (Agent::Pi, &[R, C, A, G], "baseUrl"),
        (Agent::Mcode, &[R, C, A], "custom_provider"),
        (Agent::Kimi, &[R, C, A, G], "max_context_size"),
        (Agent::Dsh, &[R, C, A], "llm-pi-ai"),
        (Agent::Agy, &[C, G], "wireProtocol"),
        (Agent::Omp, &[R, C, A, G], "providers"),
        (Agent::Copilot, &[R, C, A], "providers"),
        (Agent::WorkBuddy, &[C], "/v1/chat/completions"),
        (Agent::Codebuddy, &[C], "/v1/chat/completions"),
        (Agent::ZCode, &[R, C, A], "providerRules"),
        (Agent::Qoder, &[R, C, A], "protocol"),
    ];
    assert_eq!(matrix.len(), Agent::ALL.len());
    for &(agent, formats, marker) in matrix {
        let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
        let home = tmp.path();
        let mut app = fixture(home)?;
        for format in [R, C, A, G] {
            let request = test_request(&app, agent, format)?;
            if !formats.contains(&format) {
                assert!(app.preview(&request).is_err(), "{agent:?} {format:?}");
                assert!(app.export(&request).is_err());
                continue;
            }
            let mut run = || -> Result<()> {
                let exports = app.export(&request)?;
                let snippet = json!(exports).to_string();
                assert!(snippet.contains(marker), "{agent:?} {format:?}: {snippet}");
                assert!(snippet.contains("YOUR_API_KEY"));
                assert!(!snippet.contains("fake-upstream-secret"));
                let preview = app.preview(&request)?;
                let preview_text = json!(preview).to_string();
                assert!(
                    !preview_text.contains(LOCAL_PREFIX)
                        && !preview_text.contains("fake-upstream-secret")
                );
                let files = agent.files(home)?;
                assert!(
                    files.iter().all(|(path, _)| !path.exists()),
                    "{agent:?} wrote before confirmation"
                );
                let id = app.apply(&preview.ticket)?;
                let existing = app.client_providers(agent)?;
                assert!(
                    !existing.is_empty(),
                    "{agent:?} provider missing after apply"
                );
                let summary = json!(existing).to_string();
                assert!(
                    !summary.contains(LOCAL_PREFIX)
                        && !summary.contains("fake-upstream-secret")
                        && !summary.contains("/t/")
                );
                let binding = app.registry.find(&id).ok_or("binding")?;
                assert_eq!(
                    binding
                        .models
                        .iter()
                        .map(|(_, api)| *api)
                        .collect::<Vec<_>>(),
                    [format]
                );
                let mut text = String::new();
                for (path, _) in &files {
                    if path.exists() {
                        text.push_str(&fs::read_to_string(path).map_err(|e| e.to_string())?);
                    }
                }
                assert!(
                    text.contains(marker)
                        && text.contains(LOCAL_PREFIX)
                        && text.contains(&format!("/t/{id}")),
                    "{agent:?} {format:?} native config"
                );
                assert!(!text.contains("fake-upstream-secret"));
                let receipt = fs::read_to_string(
                    home.join("data/routing/targets").join(format!("{id}.json")),
                )
                .map_err(|e| e.to_string())?;
                assert!(
                    !receipt.contains(LOCAL_PREFIX) && !receipt.contains("fake-upstream-secret")
                );
                assert!(
                    json!(app.refresh())["problems"]
                        .as_object()
                        .is_some_and(serde_json::Map::is_empty)
                );
                app.shutdown()?;
                assert!(app.registry.find(&id).is_none());
                app.listen("http://127.0.0.1:34910/v1");
                app.resume();
                assert!(
                    app.registry.find(&id).is_some(),
                    "{agent:?} resume {}",
                    json!(app.state())["problems"]
                );
                app.release(&id)?;
                assert!(app.registry.find(&id).is_none());
                for (path, _) in files {
                    assert!(
                        !path.exists(),
                        "{agent:?} left a generated file {}",
                        path.display()
                    );
                }
                Ok(())
            };
            run().map_err(|e| format!("{agent:?} {format:?}: {e}"))?;
        }
    }
    Ok(())
}

#[test]
fn minimax_and_dsh_keep_other_providers_and_settings() -> Result<()> {
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let home = tmp.path();
    let mcode = "defaultModel: minimax/MiniMax-M3\ncustom_provider:\n  existing:\n    name: Keep\nminimax_api:\n  apiKey: keep-secret\nunknown: [a, b]\n";
    let plugin = "# user comment\n- id: other\n  name: custom-plugin\n  config:\n    value: !!js process.env.USER_VALUE\n";
    let patch = format!(
        "{plugin}- id: llm-pi-ai\n  config:\n    retryPolicy: {{mode: normal}}\n    providers:\n      existing: {{apiKeyEnv: EXISTING_KEY}}\n"
    );
    let original =
        "version: 1\nrefs:\n  EXISTING_KEY: keep-secret\nrecords:\n  native: {opaque: 42}\n";
    write(home, ".dsh/.credentials.yaml", original)?;
    write(home, ".dsh/profiles/acp/cordis.patch.yml", &patch)?;
    write(
        home,
        ".dsh/profiles/web/cordis.patch.yml",
        "# first launch\n[]\n",
    )?;
    write(home, ".minimax/config.yaml", mcode)?;
    let mut app = prepared(home)?;
    for agent in [Agent::Mcode, Agent::Dsh] {
        let preview = app.preview(&choose(&app, agent)?)?;
        let id = app.apply(&preview.ticket)?;
        let text = agent
            .files(home)?
            .into_iter()
            .map(|(p, _)| fs::read_to_string(p).unwrap_or_default())
            .collect::<String>();
        assert!(text.contains("openai-responses") && text.contains("openai-completions"));
        assert!(text.contains("keep-secret"));
        assert!(text.contains("existing"));
        if agent == Agent::Dsh {
            assert!(text.contains(plugin));
            assert!(text.contains("TURBO_DSH_"));
            assert!(
                home.join(".dsh/profiles/desktop/cordis.patch.yml")
                    .is_file()
            );
            assert!(!home.join(".dsh/profiles/headless").exists());
            assert!(!home.join(".dsh/profiles/sdk").exists());
        }
        app.release(&id)?;
    }
    let read = |file: &str| fs::read_to_string(home.join(file)).map_err(|e| e.to_string());
    assert_eq!(read(".minimax/config.yaml")?, mcode);
    assert_eq!(read(".dsh/.credentials.yaml")?, original);
    assert_eq!(
        read(".dsh/profiles/web/cordis.patch.yml")?,
        "# first launch\n[]\n"
    );
    let acp = read(".dsh/profiles/acp/cordis.patch.yml")?;
    assert!(acp.starts_with(plugin) && acp.contains("EXISTING_KEY") && !acp.contains("TURBO_DSH_"));
    Ok(())
}

#[test]
fn headless_gets_the_credentials_store_back_for_stored_keys() -> Result<()> {
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let home = tmp.path();
    let mut app = prepared(home)?;
    let headless = ".dsh/profiles/headless/cordis.patch.yml";
    for (original, expected) in [
        ("# initial\n[]\n", "disabled: false"),
        ("- id: credentials\n  disabled: true\n", "disabled: true"),
    ] {
        write(home, headless, original)?;
        let s = choose(&app, Agent::Dsh)?;
        let view = app.preview(&s)?;
        let id = app.apply(&view.ticket)?;
        let data = fs::read_to_string(home.join(headless)).map_err(|e| e.to_string())?;
        assert_eq!(data.matches("id: credentials").count(), 1);
        assert!(data.contains(expected));
        app.release(&id)?;
        assert_eq!(
            fs::read_to_string(home.join(headless)).map_err(|e| e.to_string())?,
            original
        );
    }
    Ok(())
}

#[test]
fn dsh_rejects_shadowed_providers_before_touching_any_profile() -> Result<()> {
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let home = tmp.path();
    let mut app = prepared(home)?;
    let s = choose(&app, Agent::Dsh)?;
    let view = app.preview(&s)?;
    write(
        home,
        ".dsh/cordis.patch.yml",
        "- id: llm-pi-ai\n  config: {}\n",
    )?;
    assert!(app.apply(&view.ticket).is_err());
    assert!(app.preview(&s).is_err());
    assert!(app.export(&s).is_ok());
    assert!(!home.join(".dsh/profiles").exists());
    assert!(!home.join(".dsh/.credentials.yaml").exists());
    Ok(())
}

#[test]
fn agy_key_order_and_native_plugin_updates_do_not_leave_a_local_gateway() -> Result<()> {
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let home = tmp.path();
    let name = ".gemini/config/config.json";
    let before = json!({"gateway":{"enabled":true,"url":"https://prior.example","apiKey":"original-secret","wireProtocol":"openai"},"models":{"list":[{"modelId":"prior"}]}});
    write(home, name, &before.to_string())?;
    let mut app = fixture(home)?;
    for api in [ApiFormat::OpenAiChat, ApiFormat::GeminiNative] {
        let view = app.preview(&test_request(&app, Agent::Agy, api)?)?;
        let id = app.apply(&view.ticket)?;
        let mut native: Value = super::super::read_json(&home.join(name))?.ok_or("missing")?;
        assert_eq!(native.get("models").is_some(), api == ApiFormat::OpenAiChat);
        native["plugins"] = json!({"new":true});
        native.sort_all_objects();
        write(home, name, &native.to_string())?;
        let receipt =
            fs::read_to_string(home.join("data/routing/targets").join(format!("{id}.json")))
                .map_err(|e| e.to_string())?;
        assert!(!receipt.contains("original-secret"));
        app.refresh();
        assert!(app.registry.find(&id).is_some());
        app.release(&id)?;
        let restored: Value = super::super::read_json(&home.join(name))?.ok_or("missing")?;
        assert_eq!(restored["gateway"], before["gateway"]);
        assert_eq!(restored["models"], before["models"]);
        assert_eq!(restored["plugins"]["new"], true);
        assert!(!restored.to_string().contains(LOCAL_PREFIX));
    }
    Ok(())
}

#[test]
fn releasing_one_provider_keeps_other_accounts_and_shared_native_fields() -> Result<()> {
    for agent in [
        Agent::ZCode,
        Agent::Dsh,
        Agent::Mcode,
        Agent::Kimi,
        Agent::Qoder,
        Agent::Copilot,
        Agent::OpenClaw,
        Agent::Omp,
        Agent::Hermes,
        Agent::Codebuddy,
        Agent::WorkBuddy,
    ] {
        let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
        let home = dir.path();
        if agent == Agent::Dsh {
            write(home, ".dsh/profiles/headless/cordis.patch.yml", "[]\n")?;
        }
        let mut app = prepared(home)?;
        let other = app.save_upstream(NewUpstream {
            id: None,
            name: "alternate".into(),
            base_url: "https://gateway.example/v1".into(),
            auth: Auth::Bearer,
            api_key: "test-second-credential".into(),
        })?;
        let mut first = test_request(&app, agent, ApiFormat::OpenAiChat)?;
        first.default_id = None;
        let mut models = app.state().catalog.models;
        let extra = Candidate::from_entry(
            &other,
            "another",
            &json!({"supported_endpoint_types":["openai"]}),
            "manual",
        );
        let key = extra.candidate_id.clone();
        models.push(extra);
        app.save_candidates(1, models)?;
        first.revision = 2;
        let second = Request {
            agent,
            upstream_id: other,
            revision: 2,
            model_ids: vec![key],
            ..Request::default()
        };
        let preview = app.preview(&first)?;
        let a = app.apply(&preview.ticket)?;
        let preview = app
            .preview(&second)
            .map_err(|e| format!("{agent:?} adding another account: {e}"))?;
        let b = app.apply(&preview.ticket)?;
        app.release(&a)
            .map_err(|e| format!("{agent:?} releasing first account: {e}"))?;
        app.refresh();
        assert!(app.registry.find(&b).is_some(), "{agent:?}");
        let files = agent.files(home)?;
        let text = files
            .iter()
            .map(|(p, _)| fs::read_to_string(p).unwrap_or_default())
            .collect::<String>();
        assert!(
            text.contains("another") && !text.contains("reviewer"),
            "{agent:?}"
        );
        if agent == Agent::ZCode {
            assert!(text.contains("schemaVersion") && text.contains("manualProviderModelRules"));
        }
        if agent == Agent::Dsh {
            assert!(text.contains("id: credentials"));
        }
        app.shutdown()?;
        app.listen("http://127.0.0.1:34910/v1");
        app.resume();
        assert!(
            app.registry.find(&b).is_none(),
            "{agent:?} resumed a legacy upstream"
        );
        assert!(app.retry(&b).is_err());
        app.release(&b)?;
        for (path, _) in files {
            if path.ends_with("headless/cordis.patch.yml") {
                assert_eq!(fs::read_to_string(path).map_err(|e| e.to_string())?, "[]\n");
            } else {
                assert!(!path.exists(), "{agent:?}: {}", path.display());
            }
        }
    }
    Ok(())
}

#[test]
fn native_busy_lock_stops_an_entire_application_without_removing_the_other_owner() -> Result<()> {
    for (agent, lock) in [
        (Agent::Mcode, ".minimax/config.yaml.lock"),
        (Agent::Dsh, ".dsh/profiles/web/cordis.patch.yml.lock"),
        (Agent::ZCode, ".zcode/v2/provider_config.json.lock"),
    ] {
        let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
        let home = tmp.path();
        let mut app = prepared(home)?;
        let selection = choose(&app, agent)?;
        let p = app.preview(&selection)?;
        if agent == Agent::Dsh {
            write(home, lock, "1234\n")?;
        } else {
            fs::create_dir_all(home.join(lock)).map_err(|e| e.to_string())?;
        }
        assert!(
            app.apply(&p.ticket).is_err(),
            "{agent:?} ignored concurrent writer"
        );
        assert!(home.join(lock).exists());
        assert!(agent.files(home)?.iter().all(|(path, _)| !path.exists()));
        assert!(app.state().targets.is_empty());
        if agent == Agent::Dsh {
            fs::remove_file(home.join(lock))
        } else {
            fs::remove_dir(home.join(lock))
        }
        .map_err(|e| e.to_string())?;
        let retry = app.preview(&selection)?;
        let id = app.apply(&retry.ticket)?;
        assert!(!home.join(lock).exists());
        app.release(&id)?;
    }
    Ok(())
}

#[test]
fn provider_edits_refuse_to_reserialize_tags_and_anchors() -> Result<()> {
    for native in [
        "      native: {apiKey: !!js process.env.NATIVE_KEY}\n",
        "      native: &shared {apiKeyEnv: NATIVE_KEY}\n      copy: *shared\n",
    ] {
        let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
        let mut app = prepared(tmp.path())?;
        let original = format!("- id: llm-pi-ai\n  config:\n    providers:\n{native}");
        let source = ".dsh/profiles/web/cordis.patch.yml";
        write(tmp.path(), source, &original)?;
        let selection = choose(&app, Agent::Dsh)?;
        assert!(app.preview(&selection).is_err());
        assert_eq!(
            fs::read_to_string(tmp.path().join(source)).map_err(|e| e.to_string())?,
            original
        );
    }
    Ok(())
}

#[test]
fn genai_routes_only_list_assigned_models_and_surface_client_restrictions() -> Result<()> {
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let mut app = fixture(tmp.path())?;
    let s = test_request(&app, Agent::Agy, ApiFormat::GeminiNative)?;
    let p = app.preview(&s)?;
    assert!(json!(p)["warnings"].to_string().contains("1.6.4"));
    let id = app.apply(&p.ticket)?;
    let binding = app.registry.find(&id).ok_or("missing")?;
    assert_eq!(
        binding.genai_models,
        vec![
            json!({"name":"models/gemini-2.5-flash","displayName":"gemini-2.5-flash","inputTokenLimit":128000,"supportedGenerationMethods":["generateContent","streamGenerateContent","countTokens"]})
        ]
    );
    let mut mixed = s.clone();
    mixed
        .model_ids
        .extend(test_request(&app, Agent::Agy, ApiFormat::OpenAiChat)?.model_ids);
    assert!(app.preview(&mixed).is_err());
    app.release(&id)
}

#[test]
fn provider_summary_combines_dsh_profiles_and_never_exposes_credentials() -> Result<()> {
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let home = tmp.path();
    let source = "- id: llm-pi-ai\n  config:\n    providers:\n      cove:\n        displayName: AI Cove\n        baseURL: https://account:pass@api.example:8443/private-path?key=secret\n        apiKey: sample-secret\n        apiKeyEnv: SECRET_REF\n        headers: {Authorization: hidden}\n        models: [{id: chat-test}]\n";
    write(home, ".dsh/profiles/web/cordis.patch.yml", source)?;
    write(home, ".dsh/profiles/desktop/cordis.patch.yml", source)?;
    write(
        home,
        ".dsh/profiles/acp/cordis.patch.yml",
        &source.replace("AI Cove", "Second"),
    )?;
    write(home, ".dsh/.credentials.yaml", "invalid: [")?;
    let app = Manager::new(home.into(), &home.join("data"));
    let list = json!(app.client_providers(Agent::Dsh)?);
    assert_eq!(
        list,
        json!([
            {"name":"AI Cove","origin":"https://api.example:8443","models":["chat-test"],"profiles":["web","desktop"]},
            {"name":"Second","origin":"https://api.example:8443","models":["chat-test"],"profiles":["acp"]}
        ])
    );
    assert!(!home.join("data").exists());
    assert_eq!(
        fs::read_to_string(home.join(".dsh/profiles/web/cordis.patch.yml"))
            .map_err(|e| e.to_string())?,
        source
    );
    Ok(())
}

#[test]
fn edited_profile_cannot_lose_its_live_credential_reference_on_release() -> Result<()> {
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let home = tmp.path();
    let mut app = prepared(home)?;
    let req = choose(&app, Agent::Dsh)?;
    let preview = app.preview(&req)?;
    let id = app.apply(&preview.ticket)?;
    let web = home.join(".dsh/profiles/web/cordis.patch.yml");
    let before = fs::read_to_string(&web).map_err(|e| e.to_string())?;
    let changed = before.replace("Turbo ·", "External ·");
    assert_ne!(before, changed);
    fs::write(&web, &changed).map_err(|e| e.to_string())?;
    assert!(app.release(&id).is_err());
    assert_eq!(
        fs::read_to_string(&web).map_err(|e| e.to_string())?,
        changed
    );
    assert!(home.join(".dsh/.credentials.yaml").is_file());
    assert!(
        home.join(".dsh/profiles/desktop/cordis.patch.yml")
            .is_file()
    );
    assert!(app.registry.find(&id).is_none());
    fs::write(&web, &before).map_err(|e| e.to_string())?;
    app.release(&id)?;
    assert!(!web.exists() && !home.join(".dsh/.credentials.yaml").exists());
    Ok(())
}

#[test]
fn buddy_allow_lists_and_external_models_survive_reordering() -> Result<()> {
    for (agent, relative) in [
        (Agent::WorkBuddy, ".workbuddy/models.json"),
        (Agent::Codebuddy, ".codebuddy/models.json"),
    ] {
        let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
        let home = tmp.path();
        let mut app = prepared(home)?;
        let before = json!({"models":[{"id":"old","apiKey":"unchanged"}],"availableModels":["old"],"unknown":true});
        write(home, relative, &before.to_string())?;
        let view = app.preview(&test_request(&app, agent, ApiFormat::OpenAiChat)?)?;
        let id = app.apply(&view.ticket)?;
        let mut live = super::super::read_json::<Value>(&home.join(relative))?.ok_or("missing")?;
        assert_eq!(live["availableModels"], json!(["old", "reviewer"]));
        let list = live["models"].as_array_mut().ok_or("models")?;
        list.reverse();
        list.push(json!({"id":"other","url":"https://other.example"}));
        write(home, relative, &live.to_string())?;
        app.release(&id)?;
        let restored = super::super::read_json::<Value>(&home.join(relative))?.ok_or("missing")?;
        assert_eq!(restored["models"][0], before["models"][0]);
        assert_eq!(restored["models"][1]["id"], "other");
        assert_eq!(restored["availableModels"], before["availableModels"]);
        assert_eq!(restored["unknown"], true);
        assert!(!restored.to_string().contains(LOCAL_PREFIX));
    }
    Ok(())
}

#[test]
fn auto_recognition_and_upgrade_round_trip_all_native_protocols() -> Result<()> {
    use ApiFormat::{Anthropic, GeminiNative, OpenAiChat, OpenAiResponses};
    let mut scenarios = 0;
    let mut errors = Vec::new();
    for agent in Agent::ALL {
        for api in [Anthropic, GeminiNative, OpenAiChat, OpenAiResponses] {
            if api.native_value(agent).is_none() {
                continue;
            }
            let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
            let home = tmp.path();
            let mut app = fixture(home)?;
            let req = test_request(&app, agent, api)?;
            let mut run = || -> Result<()> {
                let exported = app.export(&req)?;
                for fragment in &exported {
                    let text = fragment
                        .get("content")
                        .ok_or("fixture content")?
                        .as_str()
                        .ok_or("content")?
                        .replace("http://127.0.0.1:34910", "https://api.ai-cove.com")
                        .replace("YOUR_API_KEY", "sk-stub-credential");
                    write(
                        home,
                        fragment
                            .get("path")
                            .ok_or("fixture path")?
                            .as_str()
                            .ok_or("file")?,
                        &text,
                    )?;
                }
                let read = || {
                    agent
                        .native_documents(home, true)
                        .map(|docs| docs.into_iter().map(|d| d.value).collect::<Vec<_>>())
                };
                let original = read()?;
                let scan = agent.inspection(home, "http://127.0.0.1:34910", false)?;
                if !scan
                    .providers
                    .iter()
                    .any(|provider| provider.formats.values().any(|f| *f == api))
                {
                    return Err("model/protocol not recognized".into());
                }
                app.auto_connect(false, false);
                if !agent.available_in_release() {
                    if app.native_active(agent) || read()? != original {
                        return Err("hidden client was automatically connected".into());
                    }
                    // Keep exercising all adapters using a pre-existing explicit route.
                    app.connect_existing(agent, false)?;
                    app.rescan();
                }
                if !app.native_active(agent) {
                    return Err(format!(
                        "auto failed {}",
                        json!(app.state()).get("problems").ok_or("problems")?
                    ));
                }
                let scan = agent.inspection(home, "http://127.0.0.1:34910", false)?;
                if scan.providers.is_empty()
                    || scan
                        .providers
                        .iter()
                        .any(|p| p.route != Some(crate::routing::adapters::Route::Turbo))
                {
                    return Err("address not updated".into());
                }
                let imported = app
                    .registry
                    .find(&agent.native_id())
                    .ok_or("initial route")?;
                if !imported.requires_token() || imported.source.owner != Some(agent) {
                    return Err("imported agent credential not selected".into());
                }
                app.set_key(Some(agent), Some("sk-replacement-test"))?;
                let route = app.registry.find(&agent.native_id()).ok_or("route")?;
                if !route.requires_token() {
                    return Err("agent credential not selected".into());
                }
                app.shutdown()?;
                if read()? != original {
                    return Err("client settings did not round trip".into());
                }
                Ok(())
            };
            if let Err(error) = run() {
                errors.push(format!("{agent:?} {api:?} {error}"));
            }
            scenarios += 1;
        }
    }
    assert_eq!(scenarios, 47);
    assert!(errors.is_empty(), "{}", errors.join("\n"));
    Ok(())
}
