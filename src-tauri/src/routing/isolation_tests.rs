use super::*;
use axum::http::StatusCode;
use std::{
    net::SocketAddr,
    sync::atomic::{AtomicUsize, Ordering},
};
use tempfile::TempDir;

type TestResult<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

#[test]
fn routing_fixture_refuses_real_resources() -> TestResult {
    let dir = tempfile::Builder::new()
        .prefix("turbo-clients-")
        .tempdir()?;
    let addr: SocketAddr = "127.0.0.1:39189".parse()?;
    assert!(super::native_clients::check_resources(dir.path(), addr).is_ok());
    for address in ["127.0.0.1:44175", "203.0.113.8:39881", "127.0.0.1:0"] {
        assert!(super::native_clients::check_resources(dir.path(), address.parse()?).is_err());
    }
    assert!(
        super::native_clients::check_resources(std::path::Path::new("/Users/test"), addr).is_err()
    );
    Ok(())
}

struct Fixture {
    _temp: TempDir,
    manager: Manager,
    proxy: proxy::ProxyHandle,
    metrics: Arc<Metrics>,
    routes: Vec<(String, String)>,
    calls: Vec<Arc<AtomicUsize>>,
    servers: Vec<tokio::task::JoinHandle<()>>,
}
impl Fixture {
    async fn new() -> TestResult<Self> {
        let temp = tempfile::tempdir()?;
        let mut manager = prepared(temp.path())?;
        let other = manager.save_upstream(NewUpstream {
            id: None,
            name: "test".into(),
            base_url: "https://second.example".into(),
            auth: Auth::Bearer,
            api_key: "second-credential".into(),
        })?;
        let mut servers = vec![];
        let mut calls = vec![];
        let mut models = vec![];
        let mut addresses = vec![];
        for (id, key) in [
            (PRESET, "Bearer fake-upstream-secret"),
            (&other, "Bearer second-credential"),
        ] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
            let address = listener.local_addr()?;
            addresses.push(address);
            manager.set_fixture(id, address, false)?;
            let counter = Arc::new(AtomicUsize::new(0));
            calls.push(counter.clone());
            let router = Router::new().fallback(move |uri: Uri, headers: HeaderMap| {
                counter.fetch_add(1, Ordering::Relaxed);
                async move {
                    if uri.path() != "/gateway/v1/responses"
                        || headers.get("authorization").is_none_or(|v| v != key)
                    {
                        return StatusCode::FORBIDDEN.into_response();
                    }
                    axum::Json(json!({"id":"local_turn","status":"completed","model":"writer"}))
                        .into_response()
                }
            });
            servers.push(tokio::spawn(async move {
                let _ = axum::serve(listener, router).await;
            }));
            models.push(Candidate::from_entry(
                id,
                "writer",
                &json!({"supported_endpoint_types":["responses"]}),
                "manual",
            ));
        }
        manager.save_candidates(1, models.clone())?;
        let metrics = Arc::new(Metrics::default());
        let proxy = proxy::start_proxy_with_routes(
            ProxyOptions {
                upstream: format!("http://{}/v1", addresses[0]).parse()?,
                compression_enabled: Arc::new(AtomicBool::new(true)),
                websocket_enabled: Arc::new(AtomicBool::new(false)),
                ai_cove_private_websocket_zstd: false,
                metrics: metrics.clone(),
                listen_port: 0,
            },
            ModelPolicyStore::automatic(temp.path().join("policy")),
            None,
            manager.registry.clone(),
        )
        .await?;
        manager.listen(proxy.endpoint());
        let mut routes = vec![];
        for row in models {
            let p = manager.preview(&Request {
                agent: Agent::Pi,
                revision: 2,
                upstream_id: row.upstream_id,
                model_ids: vec![row.candidate_id],
                ..Request::default()
            })?;
            let id = manager.apply(&p.ticket)?;
            let data: Value =
                serde_json::from_slice(&fs::read(temp.path().join(".pi/agent/models.json"))?)?;
            let provider = data["providers"]
                .as_object()
                .ok_or("providers")?
                .values()
                .find(|p| p["baseUrl"].as_str().is_some_and(|u| u.contains(&id)))
                .ok_or("route")?;
            routes.push((
                provider["baseUrl"].as_str().ok_or("base")?.into(),
                provider["apiKey"].as_str().ok_or("token")?.into(),
            ));
        }
        Ok(Self {
            _temp: temp,
            manager,
            proxy,
            metrics,
            routes,
            calls,
            servers,
        })
    }
    async fn post(
        &self,
        route: usize,
        auth: usize,
        path: &str,
        body: Value,
    ) -> TestResult<StatusCode> {
        let mut request = reqwest::Client::new()
            .post(format!("{}/{}", self.routes[route].0, path))
            .body(body.to_string());
        if let Some((_, token)) = self.routes.get(auth) {
            request = request.bearer_auth(token);
        }
        let response = request.send().await?;
        let status = response.status();
        response.bytes().await?;
        Ok(status)
    }
    async fn finish(mut self, expected: [usize; 2]) -> TestResult {
        self.manager.shutdown()?;
        self.proxy.stop().await;
        for task in self.servers {
            task.abort();
        }
        for (index, count) in self.calls.iter().enumerate() {
            assert_eq!(count.load(Ordering::Relaxed), expected[index]);
        }
        Ok(())
    }
}

#[tokio::test]
async fn routing_fixture_distinguishes_targets() -> TestResult {
    let f = Fixture::new().await?;
    let (a, b) = tokio::join!(
        f.post(0, 0, "responses", json!({"model":"writer"})),
        f.post(1, 1, "responses", json!({"model":"writer"}))
    );
    assert!(a?.is_success() && b?.is_success());
    let events = json!(f.metrics.traffic_snapshot().recent_requests);
    assert_eq!(events.as_array().map(Vec::len), Some(2));
    assert_ne!(
        events[0]["origin"]["upstreamId"],
        events[1]["origin"]["upstreamId"]
    );
    assert_ne!(
        events[0]["origin"]["targetId"],
        events[1]["origin"]["targetId"]
    );
    f.finish([1, 1]).await
}

#[tokio::test]
async fn listener_blocks_conflict_and_invalid_binding() -> TestResult {
    let f = Fixture::new().await?;
    let body = json!({"model":"writer"});
    for key in [1, 2] {
        assert!(
            f.post(0, key, "responses", body.clone())
                .await?
                .is_client_error()
        );
    }
    f.manager.set_store_locked(true);
    assert!(
        f.post(0, 0, "responses", body.clone())
            .await?
            .is_client_error()
    );
    f.manager.set_store_locked(false);
    assert!(
        f.post(0, 0, "responses", body.clone())
            .await?
            .is_client_error()
    );
    assert!(f.post(1, 1, "responses", body).await?.is_success());
    f.finish([0, 1]).await
}

#[tokio::test]
async fn wire_matrix_rejects_cross_protocol_and_replay() -> TestResult {
    let f = Fixture::new().await?;
    assert!(
        f.post(0, 0, "responses", json!({"model":"writer"}))
            .await?
            .is_success()
    );
    for (path, body) in [
        ("chat/completions", json!({"model":"writer"})),
        ("responses", json!({})),
        (
            "responses",
            json!({"model":"writer","previous_response_id":"local_turn"}),
        ),
    ] {
        assert!(f.post(1, 1, path, body).await?.is_client_error());
    }
    f.finish([1, 0]).await
}

#[tokio::test]
async fn native_pi_uses_the_actual_endpoint_and_records_http_compression() -> TestResult {
    let temp = tempfile::tempdir()?;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let router = Router::new().fallback(move |uri: Uri, headers: HeaderMap, body: Bytes| {
        let _ = tx.send((headers.get("content-encoding").cloned(), body));
        async move {
            axum::Json(match uri.path() {
                "/v1/responses" => json!({"id":"resp_ok", "status":"completed"}),
                "/v1/chat/completions" => json!({"choices":[{"finish_reason":"stop"}]}),
                "/v1/messages" => json!({"type":"message", "stop_reason":"end_turn"}),
                _ => json!({"candidates":[{"finishReason":"STOP"}]}),
            })
        }
    });
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    let mut manager = prepared(temp.path())?;
    manager.point_to_fixture(addr, true)?;
    let metrics = Arc::new(Metrics::default());
    let enabled = Arc::new(AtomicBool::new(true));
    let proxy = proxy::start_proxy_with_routes(
        ProxyOptions {
            upstream: format!("http://{addr}/v1").parse()?,
            compression_enabled: enabled.clone(),
            websocket_enabled: Arc::new(AtomicBool::new(false)),
            ai_cove_private_websocket_zstd: false,
            metrics: metrics.clone(),
            listen_port: 0,
        },
        ModelPolicyStore::automatic(temp.path().join("policy")),
        None,
        manager.registry.clone(),
    )
    .await?;
    manager.listen(proxy.endpoint());
    let path = temp.path().join(".pi/agent/models.json");
    let config = json!({"providers":{"mine":{"api":"openai-completions", "baseUrl":"https://api.ai-cove.com/v1", "apiKey":"sk-pi-fixture", "models":[{"id":"same"}]}}});
    crate::routing::save_json(&path, &config)?;
    manager.auto_connect(false, false);
    let client = reqwest::Client::new();
    let base = proxy.endpoint().trim_end_matches("/v1");
    for (endpoint, api, model, len, compress) in [
        ("/v1/chat/completions", "openai_chat", "same", 4096, true),
        ("/v1/responses", "openai_responses", "same", 4096, true),
        ("/v1/messages", "anthropic", "dynamic", 4096, true),
        (
            "/v1beta/models/dynamic:generateContent",
            "gemini_native",
            "dynamic",
            4096,
            true,
        ),
        ("/v1/chat/completions", "openai_chat", "same", 12, false),
        ("/v1/responses", "openai_responses", "same", 4096, false),
    ] {
        enabled.store(compress || len < 1024, Ordering::Relaxed);
        let input = json!({"model":model, "input":"x".repeat(len)}).to_string();
        let response = client
            .post(format!("{base}/t/pi-native{endpoint}"))
            .header("content-type", "application/json; charset=utf-8")
            .header("user-agent", "codex_cli_rs/1.0")
            .bearer_auth("sk-pi-fixture")
            .body(input.clone())
            .send()
            .await?;
        assert_eq!(response.status(), StatusCode::OK);
        response.bytes().await?;
        let (encoding, bytes) = rx.recv().await.ok_or("missing upload")?;
        if compress {
            assert_eq!(
                encoding.as_ref().and_then(|v| v.to_str().ok()),
                Some("zstd")
            );
            assert_eq!(zstd::stream::decode_all(bytes.as_ref())?, input.as_bytes());
        } else {
            assert!(encoding.is_none());
            assert_eq!(bytes, input);
        }
        let snapshot = metrics.traffic_snapshot();
        let event = json!(snapshot.recent_requests.last().ok_or("no traffic event")?);
        assert_eq!(event.pointer("/origin/agent"), Some(&json!("pi")));
        assert_eq!(event.pointer("/origin/apiFormat"), Some(&json!(api)));
        assert_eq!(event.get("compressed"), Some(&json!(compress)));
        assert_eq!(event.get("result"), Some(&json!("success")));
        assert!(event.get("agent").is_none());
    }
    manager.shutdown()?;
    proxy.stop().await;
    server.abort();
    Ok(())
}

#[tokio::test]
async fn native_proxy_forwards_original_auth_then_uses_scoped_key_without_leaks() -> TestResult {
    let temp = tempfile::tempdir()?;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let router=Router::new().fallback(move |uri:Uri,headers:HeaderMap|{
        let _=tx.send((uri.path().to_owned(),headers.get("authorization").and_then(|h|h.to_str().ok()).unwrap_or("").to_owned()));
        async {axum::Json(json!({"id":"chat-result","object":"chat.completion","model":"writer","choices":[]}))}
    });
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    let mut manager = prepared(temp.path())?;
    manager.point_to_fixture(addr, true)?;
    let metrics = Arc::new(Metrics::default());
    let proxy = proxy::start_proxy_with_routes(
        ProxyOptions {
            upstream: format!("http://{addr}/v1").parse()?,
            compression_enabled: Arc::new(AtomicBool::new(false)),
            websocket_enabled: Arc::new(AtomicBool::new(false)),
            ai_cove_private_websocket_zstd: false,
            metrics: metrics.clone(),
            listen_port: 0,
        },
        ModelPolicyStore::automatic(temp.path().join("policy")),
        None,
        manager.registry.clone(),
    )
    .await?;
    manager.listen(proxy.endpoint());
    let path = temp.path().join(".pi/agent/models.json");
    let initial = json!({"providers":{"cove":{"api":"openai-completions","baseUrl":"https://api.ai-cove.com/v1","apiKey":"sk-pi-test-credential","models":[{"id":"writer"}]}}});
    crate::routing::save_json(&path, &initial)?;
    manager.auto_connect(false, false);
    let client = reqwest::Client::new();
    let read = || -> TestResult<Value> {
        let data: Value = serde_json::from_slice(&fs::read(&path)?)?;
        Ok(data.pointer("/providers/cove").ok_or("cove")?.clone())
    };
    for key in [
        "sk-pi-test-credential",
        "sk-override-test",
        "fake-upstream-secret",
    ] {
        let config = read()?;
        let base = config
            .get("baseUrl")
            .and_then(Value::as_str)
            .ok_or("base")?;
        assert!(base.starts_with("http://127.0.0.1:") && base.ends_with("/t/pi-native/v1"));
        let secret = config.get("apiKey").and_then(Value::as_str).ok_or("key")?;
        let response = client
            .post(format!("{base}/chat/completions"))
            .bearer_auth(secret)
            .body(json!({"model":"writer","messages":[]}).to_string())
            .send()
            .await?;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            rx.recv().await,
            Some(("/v1/chat/completions".to_owned(), format!("Bearer {key}")))
        );
        let list = client
            .get(format!("{base}/models"))
            .bearer_auth(secret)
            .send()
            .await?;
        assert_eq!(list.status(), StatusCode::OK);
        assert_eq!(
            rx.recv().await,
            Some(("/v1/models".to_owned(), format!("Bearer {key}")))
        );
        if key.starts_with("sk-pi") {
            manager.set_key(Some(Agent::Pi), Some("sk-override-test"))?;
        } else if key.starts_with("sk-override") {
            manager.set_key(Some(Agent::Pi), None)?;
        } else {
            manager.disconnect(Agent::Pi)?;
        }
        let stale = client
            .get(format!("{base}/models"))
            .bearer_auth(secret)
            .send()
            .await?;
        assert_eq!(stale.status(), StatusCode::UNAUTHORIZED);
        assert!(rx.try_recv().is_err());
    }
    assert_eq!(crate::routing::read_json::<Value>(&path)?, Some(initial));
    manager.shutdown()?;
    proxy.stop().await;
    server.abort();
    Ok(())
}
