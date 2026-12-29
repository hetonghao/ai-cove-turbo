//! Explicit local smoke test. Real clients only see a temporary home and a loopback fixture.
use super::*;
use std::path::Path;

pub(super) fn check_resources(home: &Path, addr: std::net::SocketAddr) -> Result<()> {
    if home.parent() != Some(std::env::temp_dir().as_path())
        || !home
            .file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with("turbo-clients-"))
        || !addr.ip().is_loopback()
        || matches!(addr.port(), 0 | 44175)
    {
        return Err("客户端测试仅允许临时目录和独立回环端口".into());
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires isolated client binaries and OS-level network isolation"]
async fn native_client_matrix() -> Result<()> {
    let dir = tempfile::Builder::new()
        .prefix("turbo-clients-")
        .tempdir()
        .map_err(|e| e.to_string())?;
    let home = dir.path();
    let addr: std::net::SocketAddr = std::env::var("TURBO_FIXTURE_UPSTREAM")
        .map_err(|_| "run via agent-client-qa.mjs")?
        .parse()
        .map_err(|_| "invalid fixture")?;
    check_resources(home, addr)?;
    let mut app = prepared(home)?;
    let upgrade = std::env::var("TURBO_QA_UPGRADE").as_deref() == Ok("1");
    if !upgrade {
        app.point_to_fixture(addr, false)?;
    }
    let metrics = Arc::new(Metrics::default());
    let proxy = proxy::start_proxy_with_routes(
        ProxyOptions {
            upstream: format!("http://{addr}/v1")
                .parse()
                .map_err(|_| "fixture URL")?,
            compression_enabled: Arc::new(AtomicBool::new(false)),
            websocket_enabled: Arc::new(AtomicBool::new(false)),
            ai_cove_private_websocket_zstd: upgrade,
            metrics: metrics.clone(),
            listen_port: 0,
        },
        ModelPolicyStore::automatic(home.join("policy.json")),
        None,
        app.registry.clone(),
    )
    .await
    .map_err(|e| e.to_string())?;
    app.listen(proxy.endpoint());
    app.prefer_websockets(false);
    let suite = std::env::var("TURBO_QA_DIALECT").unwrap_or_default();
    let gemini = if suite == "agy-gemini" {
        std::env::var("TURBO_QA_AGY_MODEL").unwrap_or_else(|_| "gemini-4-argon".into())
    } else {
        "gemini-2.5-flash".into()
    };
    let models = [
        ("writer", "openai-response"),
        ("reviewer", "openai"),
        ("claude-sonnet-4-5", "anthropic"),
        (gemini.as_str(), "gemini"),
    ]
    .into_iter()
    .map(|(name, api)| {
        Candidate::from_entry(
            PRESET,
            name,
            &json!({"supported_endpoint_types":[api],"context_window":128000}),
            "manual",
        )
    })
    .collect::<Vec<_>>();
    app.save_candidates(1, models.clone())?;
    // Only initialize Headless in this temporary home. The client owns the default model.
    let cases: Vec<(Agent, &[Candidate])> = match suite.as_str() {
        "pi-stream" => vec![(Agent::Pi, &models[..])],
        "clients" => {
            let profile = home.join(".dsh/profiles/headless");
            fs::create_dir_all(&profile).map_err(|e| e.to_string())?;
            fs::write(profile.join("cordis.patch.yml"), "[]\n").map_err(|e| e.to_string())?;
            vec![
                (Agent::Dsh, &models[..3]),
                (Agent::Mcode, &models[..3]),
                (Agent::Agy, &models[1..2]),
            ]
        }
        "agy-gemini" => vec![(Agent::Agy, &models[3..4])],
        _ => vec![
            (Agent::Codex, &models[0..1]),
            (Agent::Pi, &models[..]),
            (Agent::Opencode, &models[..]),
            (Agent::Claude, &models[2..3]),
            (Agent::Gemini, &models[3..4]),
        ],
    };
    for &(agent, selected) in &cases {
        let mut request = choose(&app, agent)?;
        request.model_ids = selected.iter().map(|m| m.candidate_id.clone()).collect();
        if !matches!(agent, Agent::Dsh | Agent::Mcode) {
            request.default_id = request.model_ids.first().cloned();
        }
        if agent == Agent::Opencode {
            if std::env::var("TURBO_QA_DIALECT").as_deref() == Ok("v2") {
                request.dialect = super::super::adapters::Dialect::V2;
            }
            for (role, candidate) in ["plan", "build"].into_iter().zip(&models) {
                request
                    .roles
                    .insert(role.to_owned(), candidate.candidate_id.clone());
            }
        }
        if upgrade {
            for item in app.export(&request)? {
                let path = Path::new(
                    item.get("path")
                        .and_then(Value::as_str)
                        .ok_or("fixture path")?,
                );
                if !path.starts_with(home) {
                    return Err("unexpected fixture path".into());
                }
                let text = item
                    .get("content")
                    .ok_or("fixture")?
                    .as_str()
                    .ok_or("fixture")?
                    .replace(
                        proxy.endpoint().trim_end_matches("/v1"),
                        "https://api.ai-cove.com",
                    )
                    .replace("YOUR_API_KEY", "sk-imported-fixture");
                // MiniMax can write shared model parameters as YAML anchors.
                // Exercise that shape with the real CLI in the isolated home.
                let text = if agent == Agent::Mcode {
                    let anchored = text.replacen("context: 128000", "context: &window 128000", 1);
                    let shared = anchored.replace("context: 128000", "context: *window");
                    assert!(shared.contains("&window") && shared.contains("*window"));
                    shared
                } else if agent == Agent::Codex && path.ends_with("config.toml") {
                    format!(
                        "{text}\n[model_providers.custom]\nname = 'custom'\nbase_url = '{}'\nwire_api = 'responses'\nexperimental_bearer_token = 'PROXY_MANAGED'\n",
                        proxy.endpoint()
                    )
                } else {
                    text
                };
                fs::create_dir_all(path.parent().ok_or("fixture parent")?)
                    .map_err(|e| e.to_string())?;
                // Client credentials require owner-only permissions, incl. DSH refs.
                crate::routing::transaction::commit(
                    &home.join("seed.json"),
                    &[crate::routing::transaction::Plan::new(
                        path.to_path_buf(),
                        crate::routing::transaction::read_current(path)?,
                        Some(text.into_bytes()),
                    )],
                )?;
            }
        } else {
            let preview = app.preview(&request)?;
            app.apply(&preview.ticket)?;
        }
    }
    if upgrade {
        app.point_to_fixture(addr, true)?;
        app.auto_connect(false, false);
        for &(agent, _) in &cases {
            if !agent.available_in_release() {
                app.connect_existing(agent, false)?;
            }
            let binding = app
                .registry
                .find(&agent.native_id())
                .ok_or("missing route")?;
            assert!(binding.requires_token() && binding.source.owner == Some(agent));
            let info = agent.inspection(home, proxy.endpoint(), false)?;
            for doc in agent.native_documents(home, false)? {
                assert!(
                    !doc.value.to_string().contains("https://api.ai-cove.com"),
                    "{agent:?} retained a direct endpoint in a native fixture"
                );
            }
            assert!(
                app.native_active(agent)
                    && !info.links.is_empty()
                    && info
                        .links
                        .iter()
                        .all(|link| link.route == crate::routing::adapters::Route::Turbo),
                "{agent:?} was not redirected to the local fixture"
            );
        }
    }
    let result = tokio::process::Command::new(
        std::env::var_os("TURBO_QA_NODE").ok_or("missing test runtime")?,
    )
    .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("../scripts/agent-client-qa.mjs"))
    .arg("invoke-clients")
    .arg(home)
    .env("TURBO_FIXTURE_ENDPOINT", proxy.endpoint())
    .status()
    .await
    .map_err(|e| e.to_string())?;
    let rows = serde_json::to_value(metrics.traffic_snapshot().recent_requests)
        .map_err(|e| e.to_string())?;
    let events = rows
        .as_array()
        .ok_or("expected events")?
        .iter()
        .map(|r| {
            json!({
                "agent": r.pointer("/origin/agent").or_else(|| r.get("agent")),
                "apiFormat": r.pointer("/origin/apiFormat"),
                "model": r.get("model"), "path": r.get("path"),
                "result": r.get("result"), "status": r.get("status"),
            })
        })
        .collect::<Vec<_>>();
    eprintln!("local mock observations {}", json!(events));
    if let Some(e) = std::env::var_os("E") {
        super::super::save_json(&Path::new(&e).join("22-native/requests.json"), &events)?;
    }
    let endpoint = proxy.endpoint().to_owned();
    app.shutdown()?;
    assert_eq!(
        app.system_reads(),
        0,
        "client requests and restore must not query the keychain"
    );
    proxy.stop().await;
    assert!(result.success(), "client checks incomplete");
    if upgrade && cases.iter().any(|(agent, _)| *agent == Agent::Codex) {
        assert!(
            events.iter().any(|r| r["agent"] == "codex"
                && r["apiFormat"].is_null()
                && r["path"] == "/v1/responses"
                && r["status"] == 200
                && r["result"] == "success"),
            "no completed Codex request on the shared endpoint"
        );
    }
    if suite == "pi-stream" {
        assert_eq!(
            events.len(),
            6,
            "four endpoints plus a two-request tool turn"
        );
        assert!(
            events
                .iter()
                .all(|e| e["status"] == 200 && e["result"] == "success")
        );
    }
    for (agent, expected) in cases {
        for model in expected {
            let api = model.api_format.ok_or("missing API")?;
            let path = api
                .endpoint(&model.raw_model_id)
                .replace(":generateContent", ":streamGenerateContent");
            assert!(
                events.iter().any(|e| e["agent"] == agent.id()
                    && e["apiFormat"] == json!(api)
                    && e["model"] == model.raw_model_id
                    && e["path"] == path
                    && e["status"] == 200
                    && e["result"] == "success"),
                "{} {} not observed",
                agent.name(),
                path
            );
        }
        for (path, kind) in agent.files(home)? {
            if path.exists() {
                if agent == Agent::Mcode && upgrade {
                    let raw = fs::read_to_string(&path).map_err(|e| e.to_string())?;
                    assert!(raw.contains("&window") && raw.contains("*window"));
                }
                let mut restored = super::super::document::Document::load(&path, kind)?;
                if upgrade && agent == Agent::Codex && path.ends_with("config.toml") {
                    let custom = restored
                        .value
                        .get_mut("model_providers")
                        .and_then(Value::as_object_mut)
                        .and_then(|providers| providers.remove("custom"));
                    assert_eq!(
                        custom,
                        Some(json!({
                            "name": "custom", "wire_api": "responses", "base_url": endpoint,
                            "experimental_bearer_token": "PROXY_MANAGED"
                        }))
                    );
                }
                let contents = restored.value.to_string();
                let keys = restored
                    .value
                    .as_object()
                    .ok_or("invalid client data")?
                    .keys()
                    .collect::<Vec<_>>();
                eprintln!("{} retained client settings {keys:?}", agent.id());
                assert!(
                    !contents.contains("turbo_local_")
                        && !contents.contains("127.0.0.1")
                        && (upgrade || !contents.contains("turbo-")),
                    "{} kept managed values",
                    agent.id()
                );
            }
        }
    }
    Ok(())
}
