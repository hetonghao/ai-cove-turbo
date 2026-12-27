use super::{
    Result,
    adapters::Agent,
    application::*,
    candidates::Candidate,
    upstreams::{Auth, NewUpstream, PRESET},
};
use serde_json::{Value, json};
use std::fs;

#[test]
fn damaged_legacy_catalog_keeps_target_recovery_available() -> Result<()> {
    let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
    let mut app = Manager::new(dir.path().into(), &dir.path().join("data"));
    let legacy = crate::catalog::fixed_catalog_path(dir.path());
    fs::create_dir_all(legacy.parent().ok_or("missing")?).map_err(|e| e.to_string())?;
    fs::write(&legacy, b"{unreadable").map_err(|e| e.to_string())?;
    app.migrate(PRESET)?;
    let snapshot = json!(app.state());
    assert!(snapshot["problems"]["legacy"].is_string());
    assert!(snapshot["problems"]["catalog"].is_null());
    assert_eq!(
        snapshot["agents"].as_array().map(Vec::len),
        Some(Agent::ALL.len())
    );
    app.listen("http://127.0.0.1:31459/v1");
    app.save_upstream(NewUpstream {
        id: Some(PRESET.into()),
        name: "AI Cove".into(),
        base_url: "https://api.ai-cove.com/v1".into(),
        auth: Auth::Bearer,
        api_key: "mock-key".into(),
    })?;
    let manual = Candidate::from_entry(
        PRESET,
        "manual",
        &json!({"supported_endpoint_types":["openai"]}),
        "manual",
    );
    app.save_candidates(0, vec![manual])?;
    let pi = choose(&app, Agent::Pi)?;
    assert!(!app.export(&pi)?.is_empty());
    let p = app.preview(&pi)?;
    app.apply(&p.ticket)?;
    app.shutdown()?;
    assert_eq!(
        fs::read(&legacy).map_err(|e| e.to_string())?,
        b"{unreadable"
    );
    fs::write(
        &legacy,
        r#"{"models":[{"slug":"manual"},{"slug":"legacy-model"}]}"#,
    )
    .map_err(|e| e.to_string())?;
    app.migrate(PRESET)?;
    app.migrate(PRESET)?;
    let book = app.state().catalog;
    assert_eq!(book.models.len(), 2);
    assert_eq!(
        book.models[0].api_format,
        Some(super::ApiFormat::OpenAiChat)
    );
    assert_eq!(book.models[1].raw_model_id, "legacy-model");
    Ok(())
}

fn field<'a>(value: &'a Value, path: &str) -> Result<&'a Value> {
    value
        .pointer(path)
        .ok_or_else(|| format!("missing field {path}"))
}

fn prepared(root: &std::path::Path) -> Result<Manager> {
    let mut app = Manager::new(root.to_path_buf(), &root.join("data"));
    app.migrate(PRESET)?;
    app.listen("http://127.0.0.1:34910/v1");
    app.save_upstream(NewUpstream {
        id: Some(PRESET.into()),
        name: "AI Cove".into(),
        base_url: "https://api.ai-cove.com/v1".into(),
        auth: Auth::Bearer,
        api_key: "fake-upstream-secret".into(),
    })?;
    let models = [("writer", "openai-response"), ("reviewer", "openai")]
        .into_iter()
        .map(|(slug, api)| {
            Candidate::from_entry(
                PRESET,
                slug,
                &json!({"supported_endpoint_types":[api]}),
                "manual",
            )
        })
        .collect();
    app.save_candidates(0, models)?;
    Ok(app)
}
fn choose(app: &Manager, agent: Agent) -> Result<Request> {
    let state = app.state();
    Ok(Request {
        agent,
        dialect: if agent == Agent::Opencode {
            super::adapters::Dialect::V1
        } else {
            super::adapters::Dialect::Auto
        },
        upstream_id: PRESET.into(),
        revision: state.catalog.revision,
        model_ids: state
            .catalog
            .models
            .iter()
            .map(|m| m.candidate_id.clone())
            .collect(),
        ..Request::default()
    })
}
#[test]
fn desktop_application_commits_selected_targets_only() -> Result<()> {
    let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
    let mut app = prepared(dir.path())?;
    let pi = choose(&app, Agent::Pi)?;
    let op = choose(&app, Agent::Opencode)?;
    let path = dir.path().join(".pi/agent/models.json");
    let preview = app.preview(&pi)?;
    assert!(!path.exists());
    assert!(
        !serde_json::to_string(&preview)
            .map_err(|e| e.to_string())?
            .contains("fake-upstream-secret")
    );
    let receipt = app.apply(&preview.ticket)?;
    assert!(app.apply(&preview.ticket).is_err());
    let pi_bytes = fs::read(&path).map_err(|e| e.to_string())?;
    let config: Value = serde_json::from_slice(&pi_bytes).map_err(|e| e.to_string())?;
    assert!(config["providers"].is_object());
    let preview = app.preview(&op)?;
    let other = app.apply(&preview.ticket)?;
    assert_ne!(receipt, other);
    app.save_candidates(1, vec![])?;
    assert_eq!(app.state().targets.len(), 2);
    assert_eq!(fs::read(&path).map_err(|e| e.to_string())?, pi_bytes);
    app.release(&receipt)?;
    assert!(!path.exists());
    assert!(app.registry.find(&other).is_some());
    app.shutdown()?;
    assert!(!dir.path().join(".config/opencode/opencode.json").exists());
    app.listen("http://127.0.0.1:34910/v1");
    app.resume();
    assert!(app.registry.find(&other).is_some());
    assert!(!path.exists());
    Ok(())
}

#[test]
fn desktop_application_rejects_stale_preview_and_partial_restore() -> Result<()> {
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let mut app = prepared(tmp.path())?;
    let pi = choose(&app, Agent::Pi)?;
    let selected = app.preview(&pi)?;
    let path = tmp.path().join(".pi/agent/models.json");
    fs::create_dir_all(path.parent().ok_or("missing")?).map_err(|e| e.to_string())?;
    fs::write(&path, "{\"providers\":{\"other\":{}}}").map_err(|e| e.to_string())?;
    assert!(app.apply(&selected.ticket).is_err());
    let exported = app.export(&pi)?;
    assert!(!json!(exported).to_string().contains("fake-upstream-secret"));
    assert!(!json!(exported).to_string().contains("other"));
    let selected = app.preview(&pi)?;
    let id = app.apply(&selected.ticket)?;
    let before = fs::read(&path).map_err(|e| e.to_string())?;
    let duplicate = app.preview(&pi)?;
    app.apply(&duplicate.ticket)?;
    assert_eq!(fs::read(&path).map_err(|e| e.to_string())?, before);
    app.release(&id)?;
    let restored: Value = serde_json::from_slice(&fs::read(path).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    assert_eq!(restored, json!({"providers":{"other":{}}}));
    Ok(())
}

use crate::proxy::{self, Metrics, ModelPolicyStore, ProxyOptions};
use axum::{
    Router,
    body::Bytes,
    http::{HeaderMap, Uri},
    response::IntoResponse,
};
use std::sync::{Arc, Mutex, atomic::AtomicBool};

#[tokio::test]
async fn wire_matrix_reaches_each_native_endpoint() -> Result<()> {
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let mut app = prepared(tmp.path())?;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| e.to_string())?;
    let addr = listener.local_addr().map_err(|e| e.to_string())?;
    app.point_to_fixture(addr, false)?;
    let observed = Arc::new(Mutex::new(vec![]));
    let recorder = observed.clone();
    let router = Router::new().fallback(move |uri: Uri, headers: HeaderMap, body: Bytes| {
        let recorder = recorder.clone();
        async move {
            let input = serde_json::from_slice::<Value>(&body).ok();
            let key_ok = headers
                .get("authorization")
                .is_some_and(|v| v == "Bearer fake-upstream-secret")
                && !headers.contains_key("x-api-key")
                && !headers.contains_key("x-ai-cove-client");
            recorder.lock().unwrap().push((
                uri.to_string(),
                key_ok,
                input.and_then(|v| v.get("model").cloned()),
            ));
            let body = match uri.path() {
                "/gateway/v1/messages" => "data: {\"type\":\"message_stop\"}\n\n",
                "/gateway/v1/chat/completions" => {
                    "data: {\"choices\":[{\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n"
                }
                "/gateway/v1/responses" => "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_fixture\",\"model\":\"writer\"}}\n\n",
                _ => "data: {\"error\":{\"message\":\"private-fixture-secret\"}}\n\n",
            };
            ([("content-type", "text/event-stream")], body).into_response()
        }
    });
    let serving = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    let metrics = Arc::new(Metrics::default());
    let proxy = proxy::start_proxy_with_routes(
        ProxyOptions {
            upstream: format!("http://{addr}/v1")
                .parse()
                .map_err(|_| "invalid URL")?,
            compression_enabled: Arc::new(AtomicBool::new(true)),
            websocket_enabled: Arc::new(AtomicBool::new(false)),
            ai_cove_private_websocket_zstd: false,
            metrics: metrics.clone(),
            listen_port: 0,
        },
        ModelPolicyStore::automatic(tmp.path().join("policy.json")),
        None,
        app.registry.clone(),
    )
    .await
    .map_err(|e| e.to_string())?;
    app.listen(proxy.endpoint());
    let mut candidates = app.state().catalog.models;
    for (name, api) in [("claude-test", "anthropic"), ("gemini-test", "gemini")] {
        candidates.push(Candidate::from_entry(
            PRESET,
            name,
            &json!({"supported_endpoint_types":[api]}),
            "manual",
        ));
    }
    app.save_candidates(1, candidates)?;
    let preview = app.preview(&choose(&app, Agent::Pi)?)?;
    let id = app.apply(&preview.ticket)?;
    let config: Value = serde_json::from_slice(
        &fs::read(tmp.path().join(".pi/agent/models.json")).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    let provider = config["providers"]
        .as_object()
        .and_then(|p| p.values().next())
        .ok_or("no provider")?;
    let token = provider["apiKey"].as_str().ok_or("no token")?;
    let client = reqwest::Client::new();
    let root = format!("{}/t/{id}", proxy.endpoint().trim_end_matches("/v1"));
    let operations = [
        ("writer", "/v1/responses"),
        ("reviewer", "/v1/chat/completions"),
        ("claude-test", "/v1/messages?beta=true"),
        (
            "gemini-test",
            "/v1beta/models/gemini-test:streamGenerateContent?alt=sse",
        ),
    ];
    for (name, path) in operations {
        let mut req = client
            .post(format!("{root}{path}"))
            .header("content-type", "application/json");
        req = if name == "claude-test" {
            req.header("x-api-key", token)
        } else if name == "gemini-test" {
            req.header("x-goog-api-key", token)
        } else {
            req.bearer_auth(token)
        };
        let response = req
            .body(json!({"model":name,"stream":true}).to_string())
            .send()
            .await
            .map_err(|e| e.to_string())?;
        assert_eq!(response.status(), 200);
        response.bytes().await.map_err(|e| e.to_string())?;
    }
    for (path, key) in [
        ("/v1/chat/completions", token),
        ("/v1/responses", "invalid"),
        ("/v1/embeddings", token),
    ] {
        let response = client
            .post(format!("{root}{path}"))
            .bearer_auth(key)
            .body(r#"{"model":"writer"}"#)
            .send()
            .await
            .map_err(|e| e.to_string())?;
        assert!(response.status().is_client_error());
    }
    let listed = client
        .get(format!("{root}/v1/models"))
        .bearer_auth(token)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    assert_eq!(listed.status(), 200);
    let listing: Value = serde_json::from_slice(&listed.bytes().await.map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    assert_eq!(listing["data"].as_array().map(Vec::len), Some(4));
    assert_eq!(listing.pointer("/data/0/id"), Some(&json!("writer")));
    assert_eq!(listing.pointer("/data/1/id"), Some(&json!("reviewer")));
    assert!(!listing.to_string().contains(token));
    let gemini = client
        .get(format!("{root}/v1beta/models"))
        .bearer_auth(token)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    assert_eq!(gemini.status(), 200);
    let response: Value = serde_json::from_slice(&gemini.bytes().await.map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    assert_eq!(response["models"].as_array().map(Vec::len), Some(1));
    assert_eq!(response["models"][0]["name"], "models/gemini-test");
    assert!(!response.to_string().contains(token));
    assert_eq!(
        client
            .get(format!("{root}/v1beta/models"))
            .send()
            .await
            .map_err(|e| e.to_string())?
            .status(),
        401
    );
    let preview = app.preview(&choose(&app, Agent::Opencode)?)?;
    let other_id = app.apply(&preview.ticket)?;
    let other_cfg: Value = serde_json::from_slice(
        &fs::read(tmp.path().join(".config/opencode/opencode.json")).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    let other_token = other_cfg["provider"]
        .as_object()
        .and_then(|p| p.values().next())
        .and_then(|p| p.pointer("/options/apiKey"))
        .and_then(Value::as_str)
        .ok_or("token")?;
    let other_root = format!("{}/t/{other_id}", proxy.endpoint().trim_end_matches("/v1"));
    let previous = r#"{"model":"writer","previous_response_id":"resp_fixture"}"#;
    for request in [
        client
            .post(format!("{root}/v1/responses"))
            .bearer_auth(other_token)
            .body(previous),
        client
            .post(format!("{other_root}/v1/responses"))
            .bearer_auth(other_token)
            .body(previous),
        client
            .post(format!("{root}/v1/responses"))
            .bearer_auth(token)
            .body(r#"{"model":"another","model":"writer"}"#),
        client
            .post(format!("{root}/v1/responses"))
            .bearer_auth(token)
            .header("x-api-key", token)
            .body(previous),
        client
            .post(format!("{root}/v1/responses?key=unexpected"))
            .bearer_auth(token)
            .body(previous),
        client
            .post(format!("{}/responses", proxy.endpoint()))
            .bearer_auth(token)
            .body(previous),
        client.get(format!("{root}/v1/models")),
    ] {
        assert!(
            request
                .send()
                .await
                .map_err(|e| e.to_string())?
                .status()
                .is_client_error()
        );
    }
    let resumed = client
        .post(format!("{root}/v1/responses"))
        .bearer_auth(token)
        .body(previous)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    assert_eq!(resumed.status(), 200);
    resumed.bytes().await.map_err(|e| e.to_string())?;
    app.revoke(PRESET)?;
    assert!(app.registry.find(&other_id).is_none());
    app.release(&other_id)?;
    app.release(&id)?;
    let expired = client
        .post(format!("{root}/v1/responses"))
        .bearer_auth(token)
        .body(r#"{"model":"writer"}"#)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    assert!(expired.status().is_client_error());
    let actual = observed.lock().map_err(|_| "recorder")?.clone();
    assert_eq!(actual.len(), 5);
    for ((name, path), seen) in operations.iter().zip(&actual) {
        assert_eq!(*seen, (format!("/gateway{path}"), true, Some(json!(name))));
    }
    let rows = serde_json::to_value(metrics.traffic_snapshot().recent_requests)
        .map_err(|e| e.to_string())?;
    assert_eq!(rows.as_array().ok_or("rows")?.len(), 5);
    assert!(
        rows.as_array()
            .ok_or("rows")?
            .iter()
            .all(|r| r["origin"]["agent"] == "pi" && r["origin"]["targetId"] == id)
    );
    assert!(
        rows.as_array()
            .ok_or("rows")?
            .iter()
            .any(|r| r["model"] == "gemini-test" && r["result"] == "error")
    );
    assert!(!rows.to_string().contains("private-fixture-secret"));
    assert!(!rows.to_string().contains(token));
    assert_eq!(metrics.snapshot().successful_responses, 0);
    proxy.stop().await;
    serving.abort();
    Ok(())
}

#[path = "native_clients.rs"]
mod native_clients;

#[test]
fn restart_refuses_legacy_upstream_and_keeps_the_cove_route() -> Result<()> {
    let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
    let mut app = prepared(dir.path())?;
    let other = app.save_upstream(NewUpstream {
        id: None,
        name: "alternate".into(),
        base_url: "https://gateway.example/v1".into(),
        auth: Auth::Bearer,
        api_key: "test-second-credential".into(),
    })?;
    let mut models = app.state().catalog.models;
    let extra = Candidate::from_entry(
        &other,
        "writer",
        &json!({"supported_endpoint_types":["openai"]}),
        "manual",
    );
    let key = extra.candidate_id.clone();
    models.push(extra);
    app.save_candidates(1, models)?;
    let mut first = choose(&app, Agent::Pi)?;
    first.model_ids.truncate(2);
    let p = app.preview(&first)?;
    let a = app.apply(&p.ticket)?;
    let second = Request {
        upstream_id: other,
        agent: Agent::Pi,
        revision: 2,
        model_ids: vec![key],
        ..Request::default()
    };
    let p = app.preview(&second)?;
    let b = app.apply(&p.ticket)?;
    app.shutdown()?;
    app.listen("http://127.0.0.1:34910/v1");
    app.resume();
    assert!(app.registry.find(&a).is_some());
    assert!(app.registry.find(&b).is_none());
    assert!(app.retry(&b).is_err());
    app.release(&b)?;
    assert!(app.registry.find(&a).is_some());
    app.release(&a)?;
    Ok(())
}

#[test]
fn agent_order_follows_candidates_on_apply_and_keeps_removed_models_last() -> Result<()> {
    let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
    let mut app = prepared(dir.path())?;
    let mut first = choose(&app, Agent::Pi)?;
    let writer = first.model_ids.remove(0);
    first.default_id = first.model_ids.first().cloned();
    let p = app.preview(&first)?;
    app.apply(&p.ticket)?;
    let path = dir.path().join(".pi/agent/models.json");
    let read = || -> Result<Vec<String>> {
        let doc = super::read_json::<Value>(&path)?.ok_or("missing config")?;
        let models = doc
            .get("providers")
            .and_then(Value::as_object)
            .and_then(|p| p.values().next())
            .and_then(|p| p.get("models")?.as_array())
            .ok_or("missing models")?;
        Ok(models
            .iter()
            .filter_map(|m| m.get("id")?.as_str().map(str::to_owned))
            .collect())
    };
    let mut addition = choose(&app, Agent::Pi)?;
    addition.model_ids = vec![writer.clone()];
    let p = app.preview(&addition)?;
    assert_eq!(
        json!(p).pointer("/selection/defaultId"),
        Some(&json!(first.default_id))
    );
    assert_eq!(json!(p).pointer("/routes/0/model"), Some(&json!("writer")));
    app.apply(&p.ticket)?;
    assert_eq!(read()?, ["writer", "reviewer"]);

    let mut catalog = app.state().catalog.models;
    catalog.reverse();
    app.save_candidates(1, catalog.clone())?;
    assert_eq!(read()?, ["writer", "reviewer"]);
    let mut reordered = choose(&app, Agent::Pi)?;
    reordered.model_ids.reverse();
    let p = app.preview(&reordered)?;
    app.apply(&p.ticket)?;
    assert_eq!(read()?, ["reviewer", "writer"]);

    catalog.retain(|m| m.candidate_id == writer);
    app.save_candidates(2, catalog)?;
    let p = app.preview(&choose(&app, Agent::Pi)?)?;
    assert_eq!(
        json!(p).pointer("/selection/defaultId"),
        Some(&json!(first.default_id))
    );
    app.apply(&p.ticket)?;
    assert_eq!(read()?, ["writer", "reviewer"]);
    app.shutdown()
}

#[test]
fn preview_reports_only_affected_rows_and_per_target_overrides() -> Result<()> {
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let mut app = prepared(tmp.path())?;
    let pi = choose(&app, Agent::Pi)?;
    let first = app.preview(&pi)?;
    app.apply(&first.ticket)?;
    let original = app.preview(&choose(&app, Agent::Opencode)?)?;
    let other = app.apply(&original.ticket)?;
    let writer = pi.model_ids.first().ok_or("writer")?.clone();
    let mut update = pi.clone();
    update.model_ids.truncate(1);
    update
        .overrides
        .insert(writer, super::ApiFormat::OpenAiChat);
    let change = app.preview(&update)?;
    let preview = json!(change);
    assert_eq!(preview["changes"]["updated"], json!(["writer"]));
    assert_eq!(preview["changes"]["retained"], json!(["reviewer"]));
    let target = app.apply(&change.ticket)?;
    assert!(
        app.registry
            .find(&target)
            .is_some_and(|b| b.allows("writer", super::ApiFormat::OpenAiChat))
    );
    assert!(
        app.registry
            .find(&other)
            .is_some_and(|b| b.allows("writer", super::ApiFormat::OpenAiResponses))
    );
    app.shutdown()
}

#[test]
fn retry_cannot_authorize_a_replacement_credential_without_confirmation() -> Result<()> {
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let mut app = prepared(tmp.path())?;
    let req = choose(&app, Agent::Pi)?;
    let p = app.preview(&req)?;
    let id = app.apply(&p.ticket)?;
    let old = app.registry.find(&id).ok_or("missing")?;
    app.save_upstream(NewUpstream {
        id: Some(PRESET.into()),
        name: "AI Cove".into(),
        base_url: "https://api.ai-cove.com/v1".into(),
        auth: Auth::Bearer,
        api_key: "test-rotated-key".into(),
    })?;
    assert!(!old.allows("writer", super::ApiFormat::OpenAiResponses));
    assert!(app.retry(&id).is_err());
    app.shutdown()?;
    app.listen("http://127.0.0.1:34910/v1");
    app.recover();
    app.resume();
    assert!(app.registry.find(&id).is_none());
    let new = app.preview(&req)?;
    app.apply(&new.ticket)?;
    assert!(app.registry.find(&id).is_some());
    app.shutdown()
}

#[test]
fn selection_cannot_overwrite_an_external_catalog_revision() -> Result<()> {
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let mut app = prepared(tmp.path())?;
    let path = tmp.path().join("data/routing/candidates.json");
    let mut external = json!(app.state().catalog);
    external["models"][0]["displayName"] = json!("external change");
    let p = app.preview(&choose(&app, Agent::Pi)?)?;
    fs::write(&path, external.to_string()).map_err(|e| e.to_string())?;
    assert!(app.apply(&p.ticket).is_err());
    assert!(app.save_candidates(1, vec![]).is_err());
    assert_eq!(
        fs::read_to_string(path).map_err(|e| e.to_string())?,
        external.to_string()
    );
    Ok(())
}

#[path = "ported_tests.rs"]
mod ported_tests;

#[test]
fn opencode_blocks_shadowed_role_or_changed_jsonc() -> Result<()> {
    let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
    let mut app = prepared(dir.path())?;
    let root = dir.path().join(".config/opencode");
    let project = dir.path().join("project");
    fs::create_dir_all(&project).map_err(|e| e.to_string())?;
    fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    fs::write(
        root.join("opencode.jsonc"),
        r#"{"agent":{"review":{"description":"existing"}}}"#,
    )
    .map_err(|e| e.to_string())?;
    let state = json!(app.state());
    let op = state["agents"]
        .as_array()
        .and_then(|a| a.iter().find(|v| v["id"] == "opencode"))
        .ok_or("OpenCode")?;
    assert_eq!(op["roles"], json!(["review"]));
    let mut r = choose(&app, Agent::Opencode)?;
    r.project = Some(project.clone());
    r.roles.insert("review".into(), r.model_ids[0].clone());
    let prefs = project.join("opencode.json");
    fs::write(
        &prefs,
        r#"{"agents":{"review":{"model":"other/previous"}}}"#,
    )
    .map_err(|e| e.to_string())?;
    assert!(app.preview(&r).is_err());
    fs::write(&prefs, r#"{"agent":{"review":{"description":"mine"}}}"#)
        .map_err(|e| e.to_string())?;
    let p = app.preview(&r)?;
    let id = app.apply(&p.ticket)?;
    let body = fs::read_to_string(&prefs).map_err(|e| e.to_string())?;
    assert!(body.contains("writer") && !body.contains("turbo_local_") && !body.contains("apiKey"));
    app.release(&id)?;
    assert!(
        fs::read_to_string(prefs)
            .map_err(|e| e.to_string())?
            .contains("mine")
    );
    Ok(())
}

#[test]
fn existing_codex_loopback_path_must_match_the_exact_local_entry() -> Result<()> {
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let mut app = prepared(tmp.path())?;
    let dir = tmp.path().join(".codex");
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let mut request = choose(&app, Agent::Codex)?;
    request.model_ids.truncate(1);
    for url in [
        "http://127.0.0.1:44175/v1/wrong",
        "http://127.0.0.1:44175/v1",
        "http://127.0.0.7/v1",
    ] {
        let body = format!("model_provider='relay'\n[model_providers.relay]\nbase_url='{url}'\n");
        fs::write(dir.join("config.toml"), body).map_err(|e| e.to_string())?;
        assert!(app.preview(&request).is_err(), "{url}");
    }
    Ok(())
}

#[test]
fn removing_an_upstream_requires_releasing_targets_and_candidates() -> Result<()> {
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let mut app = prepared(tmp.path())?;
    let other = app.save_upstream(NewUpstream {
        id: None,
        name: "alternate".into(),
        base_url: "https://gateway.example/v1".into(),
        auth: Auth::Bearer,
        api_key: "test-second-credential".into(),
    })?;
    let extra = Candidate::from_entry(
        &other,
        "writer",
        &json!({"supported_endpoint_types":["openai"]}),
        "manual",
    );
    let mut models = app.state().catalog.models;
    models.push(extra.clone());
    app.save_candidates(1, models.clone())?;
    assert!(app.remove_upstream(PRESET).is_err());
    assert!(app.remove_upstream(&other).is_err());
    let p = app.preview(&Request {
        agent: Agent::Pi,
        upstream_id: other.clone(),
        revision: 2,
        model_ids: vec![extra.candidate_id],
        ..Request::default()
    })?;
    let id = app.apply(&p.ticket)?;
    models.pop();
    app.save_candidates(2, models)?;
    assert!(app.remove_upstream(&other).is_err());
    app.release(&id)?;
    app.remove_upstream(&other)?;
    assert!(app.discovery(&other).is_err());
    assert!(app.discovery(PRESET).is_ok());
    Ok(())
}

#[test]
fn disk_edit_to_an_upstream_invalidates_preview_and_prevents_overwrite() -> Result<()> {
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let mut app = prepared(tmp.path())?;
    let p = app.preview(&choose(&app, Agent::Pi)?)?;
    let path = tmp.path().join("data/routing/upstreams.json");
    fs::write(&path, b"{broken").map_err(|e| e.to_string())?;
    assert!(app.apply(&p.ticket).is_err());
    assert!(
        app.save_upstream(NewUpstream {
            id: None,
            name: "two".into(),
            base_url: "https://example.net".into(),
            auth: Auth::Bearer,
            api_key: "testing".into()
        })
        .is_err()
    );
    assert_eq!(fs::read(path).map_err(|e| e.to_string())?, b"{broken");
    Ok(())
}

#[tokio::test]
async fn occupied_proxy_port_releases_only_stale_bindings()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let occupied = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let dir = tempfile::tempdir()?;
    let mut previous = prepared(dir.path())?;
    let p = previous.preview(&choose(&previous, Agent::Pi)?)?;
    previous.apply(&p.ticket)?;
    let pi = dir.path().join(".pi/agent/models.json");
    assert!(pi.exists());
    drop(previous);
    let runtime = crate::runtime::AppRuntime::with_listen_port(
        crate::runtime::RuntimePaths {
            config_path: dir.path().join(".codex/config.toml"),
            data_dir: dir.path().join("data"),
        },
        occupied.local_addr()?.port(),
    );
    runtime.initialize().await;
    assert!(!runtime.status().await.service_healthy);
    assert!(!pi.exists());
    assert!(!dir.path().join(".codex/config.toml").exists());
    runtime.shutdown().await?;
    drop(occupied);
    Ok(())
}

#[tokio::test]
async fn binding_credentials_reject_wrong_target_or_locked_store() -> Result<()> {
    let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
    let mut app = prepared(dir.path())?;
    let p = app.preview(&choose(&app, Agent::Pi)?)?;
    let id = app.apply(&p.ticket)?;
    let binding = app.registry.find(&id).ok_or("missing")?;
    assert!(binding.authorize().await.is_ok());
    app.set_store_locked(true);
    assert!(binding.authorize().await.is_err());
    assert!(app.registry.find(&id).is_none());
    assert!(app.retry(&id).is_err());
    app.set_store_locked(false);
    assert!(binding.authorize().await.is_err());
    app.retry(&id)?;
    assert_ne!(
        app.registry.find(&id).ok_or("binding")?.version,
        binding.version
    );
    app.shutdown()
}

#[tokio::test]
async fn discovery_rejects_stale_key_and_foreign_redirect() -> Result<()> {
    use axum::http::StatusCode;
    use std::sync::atomic::{AtomicUsize, Ordering};
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let mut app = prepared(tmp.path())?;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| e.to_string())?;
    let addr = listener.local_addr().map_err(|e| e.to_string())?;
    app.point_to_fixture(addr, false)?;
    let calls = Arc::new(AtomicUsize::new(0));
    let observed = calls.clone();
    let router=Router::new().fallback(move|uri:Uri,headers:HeaderMap|{
        let index=observed.fetch_add(1,Ordering::Relaxed);
        async move {
            assert_eq!(uri.path(),"/gateway/v1/models");
            assert_eq!(headers.get("authorization").and_then(|v|v.to_str().ok()),Some("Bearer fake-upstream-secret"));
            match index {
                0=>StatusCode::UNAUTHORIZED.into_response(),
                1=>axum::Json(json!({"data":[{"id":"writer","supported_endpoint_types":["openai-response"]}]})).into_response(),
                2=>StatusCode::FORBIDDEN.into_response(),
                3=>axum::response::Redirect::temporary(&format!("http://{addr}/other")).into_response(),
                _=>StatusCode::NOT_FOUND.into_response(),
            }
        }
    });
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    let pi = choose(&app, Agent::Pi)?;
    let (old, _, epoch) = app.discovery(PRESET)?;
    for i in 0..5 {
        let (source, headers, seq) = app.discovery(PRESET)?;
        let response = super::discover(&source, headers).await;
        let received = app.finish_discovery(&source, &seq, response);
        assert_eq!(received.is_ok(), i == 1);
        let preview = app.preview(&pi);
        if i == 0 {
            assert!(preview.is_err());
        } else {
            let warnings = json!(preview?)["warnings"].as_array().map(Vec::len);
            assert_eq!(warnings, Some(if i == 1 { 1 } else { 2 }));
        }
    }
    assert!(
        app.finish_discovery(
            &old,
            &epoch,
            Err(super::candidates::DiscoveryError::Unauthorized)
        )
        .is_err()
    );
    assert!(app.preview(&pi).is_ok());
    assert_eq!(app.state().catalog.models.len(), 2);
    assert_eq!(calls.load(Ordering::Relaxed), 5);
    server.abort();
    Ok(())
}

#[test]
fn agent_preview_preserves_siblings_and_unselected_roles() -> Result<()> {
    let root = tempfile::tempdir().map_err(|e| e.to_string())?;
    let mut app = prepared(root.path())?;
    let mut models = app.state().catalog.models;
    for m in &mut models {
        m.api_format = Some(super::ApiFormat::OpenAiResponses);
        m.context_window = Some(128000);
    }
    app.save_candidates(1, models.clone())?;
    let pi = app.preview(&choose(&app, Agent::Pi)?)?;
    let other = app.apply(&pi.ticket)?;
    let path = root.path().join(".pi/agent/models.json");
    let other_bytes = fs::read(&path).map_err(|e| e.to_string())?;
    let mut codex = choose(&app, Agent::Codex)?;
    codex.default_id = Some(models[1].candidate_id.clone());
    codex
        .roles
        .insert("review".into(), models[0].candidate_id.clone());
    let p = app.preview(&codex)?;
    let target = app.apply(&p.ticket)?;
    let r:Request=serde_json::from_value(json!({"agent":"codex","upstreamId":PRESET,"revision":2,
        "catalogOptions":[{"id":models[1].candidate_id,"visible":true,"window":64000},{"id":models[0].candidate_id,"visible":false}]})).map_err(|e|e.to_string())?;
    let p = app.preview(&r)?;
    assert_eq!(
        json!(p).pointer("/selection/customOrder"),
        Some(&json!(true))
    );
    assert_eq!(
        json!(p)["selection"]["roles"]["review"],
        models[0].candidate_id
    );
    app.apply(&p.ticket)?;
    let current: Value = serde_json::from_slice(
        &fs::read(crate::catalog::fixed_catalog_path(root.path())).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())?;
    let rows = current["models"].as_array().ok_or("models")?;
    assert!(
        rows.iter()
            .any(|m| m["slug"] == "writer" && m["visibility"] == "hide" && m["priority"] == 1)
    );
    assert!(
        rows.iter()
            .any(|m| m["slug"] == "reviewer" && m["context_window"] == 64000 && m["priority"] == 0)
    );
    assert_eq!(fs::read(path).map_err(|e| e.to_string())?, other_bytes);
    assert_eq!(app.state().catalog.models, models);
    app.release(&target)?;
    assert!(app.registry.find(&other).is_some());
    app.shutdown()
}

#[path = "isolation_tests.rs"]
mod isolation_tests;

#[path = "recognition_tests.rs"]
mod recognition_tests;
#[path = "removal_tests.rs"]
mod removal_tests;

#[path = "client_matrix_tests.rs"]
mod client_matrix_tests;

#[test]
fn cc_switch_inventory_finds_real_config_layouts_without_creating_client_files() -> Result<()> {
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let home = tmp.path();
    let known = [
        ("codex", ".codex/auth.json"),
        ("pi", ".pi/agent/models.json"),
        ("mcode", ".minimax/config.yaml"),
        ("dsh", ".dsh/profiles/desktop/cordis.patch.yml"),
        ("agy", ".gemini/config/config.json"),
    ];
    for (_, file) in known {
        let path = home.join(file);
        fs::create_dir_all(path.parent().ok_or("parent")?).map_err(|e| e.to_string())?;
        fs::write(path, "{}").map_err(|e| e.to_string())?;
    }
    let manager = Manager::new(home.into(), &home.join("data"));
    let state = json!(manager.state());
    let apps = state["agents"].as_array().ok_or("apps")?;
    assert_eq!(apps.len(), 19);
    let detected = apps
        .iter()
        .filter(|row| row["detected"] == true)
        .map(|row| row["id"].clone())
        .collect::<Vec<_>>();
    assert_eq!(detected, ["codex", "pi", "mcode", "dsh", "agy"]);
    assert!(
        apps.iter()
            .all(|row| row["visible"] == true && row["icon"].is_string())
    );
    assert!(!home.join(".gemini/settings.json").exists());
    assert!(!home.join(".dsh/profiles/web").exists());
    assert!(!home.join(".claude").exists());
    Ok(())
}

#[test]
fn visible_apps_follows_cc_switch_until_the_user_saves_a_turbo_selection() -> Result<()> {
    use crate::cc_switch::apps::VisibleApps;
    let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
    let home = tmp.path();
    let data = home.join("data");
    let settings = home.join(".cc-switch/settings.json");
    let mut visible = serde_json::Map::new();
    for app in Agent::ALL {
        visible.insert(app.id().into(), json!(app == Agent::Pi));
    }
    let cc = json!({"visibleApps":visible, "piConfigDir": home.join("custom"), "apiKey":"never-copy-me"});
    super::save_json(&settings, &cc)?;
    let manager = Manager::new(home.into(), &data);
    let ids = |manager: &Manager| -> Result<Vec<String>> {
        let state = json!(manager.state());
        assert!(!state.to_string().contains("never-copy-me"));
        Ok(state["agents"]
            .as_array()
            .ok_or("app list")?
            .iter()
            .filter(|row| row["visible"] == true)
            .filter_map(|row| row["id"].as_str().map(str::to_owned))
            .collect())
    };
    assert_eq!(ids(&manager)?, ["pi"]);
    assert!(
        json!(manager.state())
            .to_string()
            .contains("custom/models.json")
            || cfg!(windows)
    );
    let prefs = |v: &serde_json::Map<String, Value>| {
        serde_json::from_value::<VisibleApps>(json!(v)).map_err(|e| e.to_string())
    };
    visible.insert("pi".into(), json!(false));
    assert!(manager.save_visible_agents(&prefs(&visible)?).is_err());
    visible.insert("gemini".into(), json!(true));
    assert!(manager.save_visible_agents(&prefs(&visible)?).is_err());
    visible.insert("dsh".into(), json!(true));
    manager.save_visible_agents(&prefs(&visible)?)?;
    let reopened = Manager::new(home.into(), &data);
    assert_eq!(ids(&reopened)?, ["gemini", "dsh"]);
    assert_eq!(
        Agent::ALL
            .iter()
            .filter(|a| a.available_in_release())
            .count(),
        14
    );
    assert_eq!(super::read_json::<Value>(&settings)?, Some(cc));
    assert!(!home.join(".dsh").exists());
    Ok(())
}
