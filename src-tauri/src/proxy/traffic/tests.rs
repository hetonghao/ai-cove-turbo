use super::*;

use std::{error::Error, fs, io::Write};

use axum::http::{HeaderMap, HeaderValue};
use tempfile::tempdir;

fn record(timestamp_ms: u64, raw_bytes: u64) -> TrafficRecord<'static> {
    TrafficRecord {
        timestamp_ms,
        status: 200,
        path: "/v1/responses",
        raw_bytes,
        sent_bytes: raw_bytes / 2,
        transport: TrafficTransport::Http,
        result: TrafficResult::Success,
        route: None,
        failure_phase: None,
        failure_reason: None,
    }
}

#[test]
fn rolling_windows_keep_current_period_on_the_right() {
    let store = TrafficStore::default();
    store.record(record(21_000, 100));
    store.record(record(71_000, 200));

    let first = store.snapshot_at(71_000);
    assert_eq!(first.recent_requests.len(), 2);
    let minute = first
        .windows
        .iter()
        .find(|window| window.minutes == 1)
        .unwrap();
    assert_eq!(minute.buckets.len(), 6);
    assert_eq!(minute.buckets.first().unwrap().start_ms, 20_000);
    assert_eq!(minute.buckets.last().unwrap().start_ms, 70_000);
    assert_eq!(minute.buckets.last().unwrap().end_ms, 80_000);
    assert_eq!(
        minute
            .buckets
            .iter()
            .map(TrafficBucket::requests)
            .sum::<u64>(),
        2
    );

    store.record(record(81_000, 300));
    let second = store.snapshot_at(81_000);
    let minute = second
        .windows
        .iter()
        .find(|window| window.minutes == 1)
        .unwrap();
    assert_eq!(minute.buckets.first().unwrap().start_ms, 30_000);
    assert_eq!(minute.buckets.last().unwrap().start_ms, 80_000);
    assert_eq!(
        minute
            .buckets
            .iter()
            .map(TrafficBucket::requests)
            .sum::<u64>(),
        2
    );
    assert_eq!(minute.buckets.last().unwrap().requests(), 1);

    let idle = store.snapshot_at(91_000);
    let minute = idle
        .windows
        .iter()
        .find(|window| window.minutes == 1)
        .unwrap();
    assert_eq!(minute.buckets.last().unwrap().start_ms, 90_000);
}

#[test]
fn recent_requests_keep_only_the_latest_hundred() {
    let store = TrafficStore::default();
    for index in 0..101 {
        store.record(record(index * 1_000, 100));
    }

    let recent = store.snapshot_at(100_000).recent_requests;
    assert_eq!(recent.len(), 100);
    assert_eq!(recent.first().unwrap().id, 2);
    assert_eq!(recent.last().unwrap().id, 101);
}

#[test]
fn hybrid_idle_diagnostic_stays_internal_without_entering_recent_requests() {
    // Given: 一条发生在 Hybrid 空闲连接上的恢复诊断。
    let store = TrafficStore::default();
    let mut diagnostic = record(21_000, 0);
    diagnostic.status = 1002;
    diagnostic.transport = TrafficTransport::Ws;
    diagnostic.result = TrafficResult::Error;
    diagnostic.route = Some(TrafficRoute::HybridWs);
    diagnostic.failure_phase = Some(FailurePhase::HybridIdle);
    diagnostic.failure_reason = Some("unexpected idle upstream binary message");

    // When: 诊断进入持久化流量存储。
    store.record(diagnostic);
    let snapshot = store.snapshot_at(21_000);

    // Then: 空闲诊断不进入用户请求列表，统计窗口和路由计数也不增加。
    assert!(snapshot.recent_requests.is_empty());
    assert!(
        snapshot
            .windows
            .iter()
            .flat_map(|window| &window.buckets)
            .all(|bucket| bucket.requests() == 0)
    );
    assert_eq!(store.route_counts(), TrafficRouteCounts::default());
}

#[test]
fn persisted_traffic_round_trips() -> Result<(), Box<dyn Error>> {
    let root = tempdir()?;
    let path = root.path().join("traffic.jsonl");
    let store = TrafficStore::default();
    store.record(record(21_000, 100));
    store.save(&path)?;
    store.record(record(31_000, 200));
    store.save(&path)?;

    let restored = TrafficStore::load_at(&path, 31_000);

    let recent = restored.snapshot_at(31_000).recent_requests;
    assert_eq!(recent.len(), 2);
    let event = recent.first().unwrap();
    assert_eq!(event.id, 1);
    assert_eq!(event.raw_bytes, 100);
    assert_eq!(lock(&restored.state).buckets.len(), 2);
    assert_eq!(
        fs::read_to_string(path)?
            .lines()
            .filter(|line| !line.is_empty())
            .count(),
        2
    );
    Ok(())
}

#[test]
fn traffic_recovery_skips_corrupt_lines_and_accepts_a_final_line_without_newline()
-> Result<(), Box<dyn Error>> {
    let root = tempdir()?;
    let path = root.path().join("traffic.jsonl");
    let store = TrafficStore::default();
    store.record(record(21_000, 100));
    store.save(&path)?;
    OpenOptions::new()
        .append(true)
        .open(&path)?
        .write_all(b"\xff{\n")?;
    store.record(record(31_000, 200));
    store.save(&path)?;
    let data = fs::read(&path)?;
    fs::write(&path, data.strip_suffix(b"\n").ok_or("missing newline")?)?;

    let restored = TrafficStore::load_at(&path, 31_000);
    let recent = restored.snapshot_at(31_000).recent_requests;
    assert_eq!(
        recent
            .iter()
            .map(|event| event.raw_bytes)
            .collect::<Vec<_>>(),
        [100, 200]
    );
    assert_eq!(lock(&restored.state).buckets.len(), 2);
    Ok(())
}

#[test]
fn persisted_traffic_ignores_a_damaged_utf8_tail() -> Result<(), Box<dyn Error>> {
    let root = tempdir()?;
    let path = root.path().join("traffic.jsonl");
    let store = TrafficStore::default();
    store.record(record(21_000, 100));
    store.save(&path)?;
    fs::OpenOptions::new()
        .append(true)
        .open(&path)?
        .write_all(&[0xff])?;

    let restored = TrafficStore::load_at(&path, 21_000);

    assert_eq!(restored.snapshot_at(21_000).recent_requests.len(), 1);
    Ok(())
}

#[test]
fn persisted_route_counts_round_trip() -> Result<(), Box<dyn Error>> {
    let root = tempdir()?;
    let path = root.path().join("traffic.jsonl");
    let store = TrafficStore::default();
    for route in [
        TrafficRoute::HybridWs,
        TrafficRoute::HybridColdStartHttp,
        TrafficRoute::HybridRecoveryHttp,
        TrafficRoute::HybridPolicyHttp,
        TrafficRoute::HybridCapabilityHttp,
        TrafficRoute::HybridLargeRequestHttp,
        TrafficRoute::DirectHttp,
    ] {
        let mut outcome = record(21_000, 0);
        outcome.route = Some(route);
        store.record(outcome);
    }
    store.save(&path)?;

    let restored = TrafficStore::load_at(&path, 21_000);

    assert_eq!(
        restored.route_counts(),
        TrafficRouteCounts {
            hybrid_ws: 1,
            hybrid_cold_start_http: 1,
            hybrid_recovery_http: 1,
            hybrid_policy_http: 1,
            hybrid_capability_http: 1,
            hybrid_large_request_http: 1,
            direct_http: 1,
        }
    );
    Ok(())
}

#[test]
fn reset_displayed_route_counts_preserves_hidden_large_request_count() -> Result<(), Box<dyn Error>>
{
    let root = tempdir()?;
    let path = root.path().join("traffic.jsonl");
    let store = TrafficStore::default();
    for route in [
        TrafficRoute::HybridWs,
        TrafficRoute::HybridColdStartHttp,
        TrafficRoute::HybridRecoveryHttp,
        TrafficRoute::HybridPolicyHttp,
        TrafficRoute::HybridCapabilityHttp,
        TrafficRoute::HybridLargeRequestHttp,
        TrafficRoute::DirectHttp,
    ] {
        let mut outcome = record(21_000, 0);
        outcome.route = Some(route);
        store.record(outcome);
    }
    store.save(&path)?;

    store.reset_displayed_route_counts();
    store.save(&path)?;
    let counts = TrafficStore::load_at(&path, 21_000).route_counts();

    assert_eq!(counts.hybrid_ws, 0);
    assert_eq!(counts.hybrid_cold_start_http, 0);
    assert_eq!(counts.hybrid_recovery_http, 0);
    assert_eq!(counts.hybrid_policy_http, 0);
    assert_eq!(counts.hybrid_capability_http, 0);
    assert_eq!(counts.hybrid_large_request_http, 1);
    assert_eq!(counts.direct_http, 0);
    Ok(())
}

#[test]
fn persisted_route_counts_accept_legacy_shape() -> Result<(), Box<dyn Error>> {
    let counts: TrafficRouteCounts = serde_json::from_value(serde_json::json!({
        "hybridWs": 1,
        "hybridColdStartHttp": 2,
        "hybridRecoveryHttp": 3,
        "directHttp": 4
    }))?;

    assert_eq!(counts.hybrid_large_request_http, 0);
    Ok(())
}

#[test]
fn persisted_traffic_keeps_websocket_failure_context() -> Result<(), Box<dyn Error>> {
    let root = tempdir()?;
    let path = root.path().join("traffic.jsonl");
    let delta = serde_json::json!({
        "latestTimestampMs": 21_000,
        "nextId": 1,
        "recentRequests": [{
            "id": 1,
            "timestampMs": 21_000,
            "status": 1012,
            "path": "/v1/responses",
            "rawBytes": 0,
            "sentBytes": 0,
            "transport": "WS",
            "result": "error",
            "failurePhase": "hybridIdle",
            "failureReason": "restart"
        }],
        "buckets": []
    });
    fs::write(&path, format!("{delta}\n"))?;

    let restored = TrafficStore::load_at(&path, 21_000);
    let snapshot = restored.snapshot_at(21_000);
    let event = serde_json::to_value(
        snapshot
            .recent_requests
            .first()
            .ok_or("restored websocket failure missing")?,
    )?;

    assert_eq!(
        event.get("failurePhase"),
        Some(&serde_json::json!("hybridIdle"))
    );
    assert_eq!(
        event.get("failureReason"),
        Some(&serde_json::json!("restart"))
    );
    Ok(())
}

#[test]
fn persisted_traffic_keeps_optional_timing_measurements() -> Result<(), Box<dyn Error>> {
    let store = TrafficStore::default();
    store.record_with_first_frame_timing_and_metadata(
        record(21_000, 100),
        Some(120),
        Some(420),
        Some(1_800),
        None,
    );

    let event = serde_json::to_value(
        store
            .snapshot_at(21_000)
            .recent_requests
            .into_iter()
            .next()
            .ok_or("timed request missing")?,
    )?;

    assert_eq!(event.get("firstTokenMs"), Some(&serde_json::json!(420)));
    assert_eq!(event.get("durationMs"), Some(&serde_json::json!(1_800)));
    assert_eq!(event.get("firstFrameMs"), Some(&serde_json::json!(120)));
    Ok(())
}

#[test]
fn request_details_preserve_model_and_connection_context() -> Result<(), Box<dyn Error>> {
    let store = TrafficStore::default();
    store.record_with_timing_and_metadata(
        record(21_000, 100),
        Some(420),
        Some(1_800),
        Some(RequestMetadata {
            model: Some("gpt-5.3-codex".to_owned()),
            reasoning_effort: Some("high".to_owned()),
            body_bytes: Some(80),
            thread_id: Some("thread-123".to_owned()),
            session_id: Some("7".to_owned()),
            connection_id: Some("42".to_owned()),
            ..RequestMetadata::default()
        }),
    );

    let event = serde_json::to_value(
        store
            .snapshot_at(21_000)
            .recent_requests
            .into_iter()
            .next()
            .ok_or("request detail event missing")?,
    )?;
    assert_eq!(
        event.get("reasoningEffort"),
        Some(&serde_json::json!("high"))
    );
    assert_eq!(event.get("bodyBytes"), Some(&serde_json::json!(80)));
    assert_eq!(
        event.get("model"),
        Some(&serde_json::json!("gpt-5.3-codex"))
    );
    assert_eq!(
        event.get("threadId"),
        Some(&serde_json::json!("thread-123"))
    );
    assert_eq!(event.get("sessionId"), Some(&serde_json::json!("7")));
    assert_eq!(event.get("connectionId"), Some(&serde_json::json!("42")));
    Ok(())
}

#[test]
fn temporary_session_name_stays_out_of_persisted_request_events() -> Result<(), Box<dyn Error>> {
    let mut metadata = RequestMetadata::default();
    metadata.thread_id = Some("thread-123".to_owned());
    metadata.temporary_name = Some("临时名称".to_owned());
    let store = TrafficStore::default();
    store.record_with_timing_and_metadata(record(21_000, 100), None, None, Some(metadata));

    let event = serde_json::to_value(
        store
            .snapshot_at(21_000)
            .recent_requests
            .into_iter()
            .next()
            .ok_or("request event missing")?,
    )?;
    assert!(event.get("temporaryName").is_none());
    Ok(())
}

#[test]
fn request_metadata_reads_model_and_codex_ids() {
    let mut headers = HeaderMap::new();
    headers.insert("session-id", HeaderValue::from_static("session-header"));
    let payload = serde_json::json!({
        "model": "gpt-5.3-codex",
        "reasoning": { "effort": "xhigh" },
        "client_metadata": {
            "session_id": "session-body",
            "thread_id": "thread-flat",
            "x-codex-turn-metadata": r#"{"session_id":"session-turn","thread_id":"thread-canonical"}"#,
        },
    });

    let metadata = request_metadata(&headers, payload.to_string().as_bytes());

    assert_eq!(metadata.model.as_deref(), Some("gpt-5.3-codex"));
    assert_eq!(metadata.reasoning_effort.as_deref(), Some("xhigh"));
    let flat = request_metadata(&headers, br#"{"reasoning_effort":"low"}"#);
    assert_eq!(flat.reasoning_effort.as_deref(), Some("low"));
    assert_eq!(metadata.thread_id.as_deref(), Some("thread-canonical"));
    assert_eq!(metadata.session_id.as_deref(), Some("session-turn"));
}

#[test]
fn shared_endpoint_recognizes_client_products_without_trusting_the_log_header()
-> Result<(), Box<dyn Error>> {
    let mut headers = HeaderMap::new();
    headers.insert("x-ai-cove-agent", HeaderValue::from_static("0"));
    assert!(header_agent(&headers).is_none());
    for app in Agent::ALL {
        headers.insert(
            "user-agent",
            HeaderValue::from_str(&format!("{}/1.0", app.id()))?,
        );
        assert_eq!(header_agent(&headers), Some(app));
    }
    for (name, app) in [
        ("codex_chatgpt_desktop", Agent::Codex),
        ("Claude-Code", Agent::Claude),
        ("Pi-Coding-Agent", Agent::Pi),
        ("MiniMax-Code", Agent::Mcode),
        ("DeepSeek-Harness", Agent::Dsh),
        ("Antigravity", Agent::Agy),
    ] {
        headers.insert(
            "user-agent",
            HeaderValue::from_str(&format!("{name}/1.2.3 (test)"))?,
        );
        assert_eq!(header_agent(&headers), Some(app));
    }
    Ok(())
}

#[test]
fn codex_client_evidence_labels_legacy_traffic_without_creating_a_binding()
-> Result<(), Box<dyn Error>> {
    let store = TrafficStore::default();
    let payload = br#"{"model":"same","client_metadata":{"x-codex-turn-metadata":"{\"thread_id\":\"abc\"}"}}"#;
    let mut headers = HeaderMap::new();
    let from_turn = request_metadata(&headers, payload);
    headers.insert("user-agent", HeaderValue::from_static("codex_cli_rs/1.0"));
    let from_client = request_metadata(&headers, br#"{"model":"same"}"#);
    headers.insert(
        "user-agent",
        HeaderValue::from_static("custom-codex-proxy/1.0"),
    );
    headers.insert("thread-id", HeaderValue::from_static("generic"));
    let manual = request_metadata(&headers, br#"{"model":"same"}"#);
    for item in [from_turn, from_client, manual] {
        store.record_with_timing_and_metadata(record(121_000, 100), None, None, Some(item));
    }
    let snapshot = store.snapshot_at(121_000);
    for (event, expected) in snapshot.recent_requests.iter().zip([true, true, false]) {
        assert_eq!(
            event.is_successful_responses_for(Some("same"), None),
            expected
        );
    }
    let events = serde_json::to_value(&snapshot.recent_requests)?;
    let entries = events.as_array().ok_or("missing events")?;
    assert_eq!(entries.len(), 3);
    for (index, event) in entries.iter().enumerate() {
        assert!(event.get("origin").is_none());
        assert_eq!(
            event.get("agent").and_then(serde_json::Value::as_str),
            (index < 2).then_some("codex")
        );
    }
    assert!(!events.to_string().contains("codex_cli_rs"));
    let totals = &snapshot
        .windows
        .first()
        .ok_or("window")?
        .buckets
        .last()
        .ok_or("bucket")?;
    assert_eq!(totals.requests(), 3);
    let codex = totals
        .series
        .iter()
        .find(|s| s.agent.as_deref() == Some("codex"))
        .ok_or("codex series")?;
    assert_eq!(codex.requests, 2);
    assert!(codex.upstream_id.is_none());
    Ok(())
}

#[test]
fn persisted_legacy_events_without_timing_remain_readable() -> Result<(), Box<dyn Error>> {
    let root = tempdir()?;
    let path = root.path().join("traffic.jsonl");
    let delta = serde_json::json!({
        "latestTimestampMs": 21_000,
        "nextId": 1,
        "recentRequests": [{
            "id": 1,
            "timestampMs": 21_000,
            "status": 200,
            "path": "/v1/responses",
            "rawBytes": 100,
            "sentBytes": 50,
            "transport": "HTTP",
            "result": "success"
        }],
        "buckets": []
    });
    fs::write(&path, format!("{delta}\n"))?;

    let event = serde_json::to_value(
        TrafficStore::load_at(&path, 21_000)
            .snapshot_at(21_000)
            .recent_requests
            .into_iter()
            .next()
            .ok_or("legacy event missing")?,
    )?;
    assert!(event.get("firstTokenMs").is_none());
    assert!(event.get("durationMs").is_none());
    Ok(())
}

#[test]
fn hourly_compaction_discards_data_older_than_twenty_five_hours() -> Result<(), Box<dyn Error>> {
    let root = tempdir()?;
    let path = root.path().join("traffic.jsonl");
    let store = TrafficStore::default();
    store.record(record(10_000, 100));
    store.save(&path)?;
    store.compact_at(&path, 10_000 + RETENTION_MS + BASE_BUCKET_MS)?;

    let restored = TrafficStore::load_at(&path, 10_000 + RETENTION_MS + BASE_BUCKET_MS);

    assert!(lock(&restored.state).buckets.is_empty());
    assert!(
        restored
            .snapshot_at(10_000 + RETENTION_MS + BASE_BUCKET_MS)
            .recent_requests
            .is_empty()
    );
    assert_eq!(
        fs::read_to_string(path)?
            .lines()
            .filter(|line| !line.is_empty())
            .count(),
        1
    );
    Ok(())
}

#[test]
fn observation_separates_two_bindings_and_historical_rows() -> Result<(), Box<dyn Error>> {
    let tmp = tempdir()?;
    let file = tmp.path().join("traffic.jsonl");
    let store = TrafficStore::default();
    let now = now_ms();
    store.record(record(now, 100));
    for agent in ["pi", "opencode"] {
        let metadata = RequestMetadata {
            origin: Some(RequestOrigin {
                agent: agent.into(),
                target_id: agent.into(),
                upstream_id: "one".into(),
                version: "now".into(),
                api_format: crate::routing::ApiFormat::OpenAiResponses,
            }),
            model: Some("same".into()),
            ..RequestMetadata::default()
        };
        store.record_with_timing_and_metadata(record(now, 80), None, Some(10), Some(metadata));
    }
    store.save(&file)?;
    let reload = TrafficStore::load(&file).snapshot_at(now);
    let json = serde_json::to_value(&reload.windows)?;
    let series = json[0]["buckets"].as_array().unwrap().last().unwrap()["series"]
        .as_array()
        .unwrap();
    assert_eq!(series.len(), 3);
    assert_eq!(
        series.iter().find(|r| r["agent"] == "pi").unwrap()["requests"],
        1
    );
    assert_eq!(
        series.iter().find(|r| r["agent"] == "opencode").unwrap()["upstreamId"],
        "one"
    );
    Ok(())
}
