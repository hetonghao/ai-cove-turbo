use std::{
    collections::{HashMap, HashSet},
    fmt,
    net::{Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use axum::{
    Router,
    body::{Body, Bytes},
    extract::{Request as AxumRequest, State},
    http::{HeaderMap, HeaderName, Method, Response, StatusCode, Uri, Version, header},
    response::IntoResponse,
    routing::get,
};
use http_body_util::Empty;
use hyper_rustls::{ConfigBuilderExt, HttpsConnector, HttpsConnectorBuilder};
use hyper_util::{
    client::legacy::{Client, connect::HttpConnector},
    rt::{TokioExecutor, TokioIo},
};
use serde::Serialize;
use tokio::{io::copy_bidirectional, net::TcpListener, sync::oneshot, task::JoinHandle};
use url::Url;

mod bindings;
#[path = "codex_auth.rs"]
mod codex_auth;
mod compression;
mod continuation_merge;
#[cfg(test)]
#[path = "proxy/continuation_merge_tests.rs"]
mod continuation_merge_tests;
mod deepseek_history;
#[cfg(test)]
#[path = "proxy/deepseek_history_tests.rs"]
mod deepseek_history_tests;
mod gemini_history;
#[cfg(test)]
#[path = "proxy/gemini_history_tests.rs"]
mod gemini_history_tests;
mod hybrid;
mod hybrid_pool;
#[path = "model_policy.rs"]
mod model_policy;
pub(crate) use model_policy::{ModelPolicyStatus, ModelPolicyStore, ModelPolicyUpdate};
pub(crate) use transport_capability::CapabilityModelStatus;
#[cfg(test)]
pub(crate) use transport_capability::CapabilityTransport;
mod network_diagnostics;
mod private_websocket;
#[cfg(test)]
#[path = "proxy/private_websocket_benchmark.rs"]
pub(crate) mod private_websocket_benchmark;
mod request_body;
mod session_name_hint;
mod timing;
pub(crate) mod traffic;
#[path = "transport_capability.rs"]
mod transport_capability;

use compression::CompressionScheduler;

pub(crate) async fn effective_auth_headers(config_path: Option<&Path>) -> Option<HeaderMap> {
    codex_auth::effective_auth_headers(config_path).await
}

pub(crate) use hybrid_pool::ConnectionSnapshot;
use private_websocket::{PrivateTlsConfig, client_upgrade_response};
use timing::{HttpTiming, HttpTimingControl, HttpTimingInput, instrument_http_stream};

#[cfg(test)]
use private_websocket::encode_private_message_async;

#[cfg(test)]
use private_websocket::{
    PRIVATE_ENVELOPE_HEADER_BYTES, PRIVATE_WEBSOCKET_SUBPROTOCOL, decode_private_message,
    encode_private_message,
};

const AGENT_HEADER: &str = "x-ai-cove-agent";
const SESSION_NAME_HINT_LIMIT: usize = 256;
pub(crate) const MIN_COMPRESSION_INPUT_BYTES: usize = 1024;
const PRIVATE_TLS_SESSION_CACHE_SIZE: usize = 256;
const fn turbo_client_version() -> &'static str {
    if cfg!(target_os = "windows") {
        concat!("win/", env!("CARGO_PKG_VERSION"))
    } else if cfg!(target_os = "macos") {
        concat!("mac/", env!("CARGO_PKG_VERSION"))
    } else {
        concat!("other/", env!("CARGO_PKG_VERSION"))
    }
}
const HOP_BY_HOP_HEADERS: [&str; 8] = [
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
];
const FIRST_OUTPUT_EVENT_TYPES: [&str; 4] = [
    "response.output_text.delta",
    "response.reasoning_summary_text.delta",
    "response.function_call_arguments.delta",
    "response.audio.delta",
];

#[derive(Debug)]
pub(crate) struct ProxyOptions {
    pub(crate) upstream: Url,
    pub(crate) compression_enabled: Arc<AtomicBool>,
    pub(crate) websocket_enabled: Arc<AtomicBool>,
    pub(crate) ai_cove_private_websocket_zstd: bool,
    pub(crate) metrics: Arc<Metrics>,
    pub(crate) listen_port: u16,
}

#[derive(Debug, Default)]
pub(crate) struct Metrics {
    requests: AtomicU64,
    successful_responses: AtomicU64,
    raw_bytes: AtomicU64,
    sent_bytes: AtomicU64,
    compression_verified: AtomicBool,
    websocket_verified: AtomicBool,
    websocket_zstd_verified: AtomicBool,
    websocket_handshakes: AtomicU64,
    websocket_active: AtomicU64,
    websocket_failures: AtomicU64,
    websocket_messages: AtomicU64,
    websocket_raw_bytes: AtomicU64,
    websocket_sent_bytes: AtomicU64,
    http_fallbacks: AtomicU64,
    maintenance_cycles: AtomicU64,
    maintenance_cycle_elapsed_ms: AtomicU64,
    maintenance_probe_started: AtomicU64,
    maintenance_probe_completed: AtomicU64,
    maintenance_probe_failed: AtomicU64,
    maintenance_probe_timeouts: AtomicU64,
    maintenance_slow_cycles: AtomicU64,
    maintenance_probe_active: AtomicU64,
    maintenance_probe_max_concurrency: AtomicU64,
    session_name_hints: Mutex<HashMap<String, String>>,
    traffic: traffic::TrafficStore,
    #[cfg(test)]
    traffic_recorded: tokio::sync::Notify,
    #[cfg(test)]
    maintenance_probe_started_notify: tokio::sync::Notify,
}

#[derive(Clone, Copy, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MetricsSnapshot {
    pub(crate) requests: u64,
    pub(crate) successful_responses: u64,
    pub(crate) raw_bytes: u64,
    pub(crate) sent_bytes: u64,
    pub(crate) compression_verified: bool,
    pub(crate) websocket_verified: bool,
    pub(crate) websocket_zstd_verified: bool,
    pub(crate) websocket_handshakes: u64,
    pub(crate) websocket_active: u64,
    pub(crate) websocket_failures: u64,
    pub(crate) websocket_messages: u64,
    pub(crate) websocket_raw_bytes: u64,
    pub(crate) websocket_sent_bytes: u64,
    pub(crate) http_fallbacks: u64,
    pub(crate) maintenance_cycles: u64,
    pub(crate) maintenance_cycle_elapsed_ms: u64,
    pub(crate) maintenance_probe_started: u64,
    pub(crate) maintenance_probe_completed: u64,
    pub(crate) maintenance_probe_failed: u64,
    pub(crate) maintenance_probe_timeouts: u64,
    pub(crate) maintenance_slow_cycles: u64,
    pub(crate) maintenance_probe_max_concurrency: u64,
    pub(crate) hybrid_ws: u64,
    pub(crate) hybrid_cold_start_http: u64,
    pub(crate) hybrid_recovery_http: u64,
    pub(crate) hybrid_policy_http: u64,
    pub(crate) hybrid_capability_http: u64,
    pub(crate) hybrid_large_request_http: u64,
    pub(crate) direct_http: u64,
    pub(crate) compression_encode_count: u64,
    pub(crate) compression_decode_count: u64,
    pub(crate) compression_queue_wait_ms: u64,
    pub(crate) compression_work_time_ms: u64,
    pub(crate) compression_failures: u64,
    pub(crate) compression_fast_path_count: u64,
}

#[derive(Clone, Copy)]
struct HttpRequestMetric<'a> {
    path: &'a str,
    status: u16,
    raw_bytes: usize,
    sent_bytes: usize,
    compressed: bool,
    result: traffic::TrafficResult,
    route: traffic::TrafficRoute,
    failure_reason: Option<&'a str>,
}

#[derive(Clone, Copy)]
struct HttpTraffic {
    result: traffic::TrafficResult,
    route: traffic::TrafficRoute,
}

fn is_first_output_event_type(event_type: &str) -> bool {
    FIRST_OUTPUT_EVENT_TYPES.contains(&event_type)
}

impl HttpTraffic {
    const DIRECT: Self = Self {
        result: traffic::TrafficResult::Success,
        route: traffic::TrafficRoute::DirectHttp,
    };
    const HYBRID_COLD_START: Self = Self {
        result: traffic::TrafficResult::Success,
        route: traffic::TrafficRoute::HybridColdStartHttp,
    };
    const HYBRID_RECOVERY: Self = Self {
        result: traffic::TrafficResult::Fallback,
        route: traffic::TrafficRoute::HybridRecoveryHttp,
    };
    const HYBRID_POLICY: Self = Self {
        result: traffic::TrafficResult::Success,
        route: traffic::TrafficRoute::HybridPolicyHttp,
    };
    const HYBRID_CAPABILITY: Self = Self {
        result: traffic::TrafficResult::Success,
        route: traffic::TrafficRoute::HybridCapabilityHttp,
    };
    const HYBRID_LARGE_REQUEST: Self = Self {
        result: traffic::TrafficResult::Success,
        route: traffic::TrafficRoute::HybridLargeRequestHttp,
    };
}

const fn is_context_length_exceeded(code: u16) -> bool {
    matches!(code, 413 | 1009)
}

// Rust 1.89 predates AtomicU64::try_update. Never wrap a duplicate close to u64::MAX.
fn decrement_if_positive(counter: &AtomicU64) {
    let mut current = counter.load(Ordering::Relaxed);
    while let Some(next) = current.checked_sub(1) {
        match counter.compare_exchange_weak(current, next, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => break,
            Err(observed) => current = observed,
        }
    }
}

impl Metrics {
    pub(crate) fn load_traffic(path: &Path) -> Self {
        Self {
            traffic: traffic::TrafficStore::load(path),
            ..Self::default()
        }
    }

    pub(crate) fn save_traffic(&self, path: &Path) -> std::io::Result<()> {
        self.traffic.save(path)
    }

    pub(crate) async fn wait_for_traffic_changes(&self) {
        self.traffic.wait_for_changes().await;
    }

    pub(crate) fn compact_traffic(&self, path: &Path) -> std::io::Result<()> {
        self.traffic.compact(path)
    }

    pub(crate) fn observe_session_name_hint(&self, metadata: &traffic::RequestMetadata) {
        let (Some(thread_id), Some(name)) = (
            metadata.thread_id.as_ref(),
            metadata.temporary_name.as_ref(),
        ) else {
            return;
        };
        if thread_id.is_empty() || name.is_empty() {
            return;
        }
        let Ok(mut hints) = self.session_name_hints.lock() else {
            return;
        };
        if hints.contains_key(thread_id) {
            return;
        }
        hints.insert(thread_id.clone(), name.clone());
        if hints.len() > SESSION_NAME_HINT_LIMIT
            && let Some(key) = hints.keys().find(|key| key.as_str() != thread_id).cloned()
        {
            hints.remove(&key);
        }
    }

    pub(crate) fn take_session_name_hints(&self) -> HashMap<String, String> {
        match self.session_name_hints.lock() {
            Ok(mut hints) => std::mem::take(&mut *hints),
            Err(poisoned) => std::mem::take(&mut *poisoned.into_inner()),
        }
    }

    pub(crate) fn reset_route_metrics(&self) {
        self.traffic.reset_displayed_route_counts();
    }

    pub(crate) fn snapshot(&self) -> MetricsSnapshot {
        let route_counts = self.traffic.route_counts();
        let compression = CompressionScheduler::shared().metrics_snapshot();
        MetricsSnapshot {
            requests: self.requests.load(Ordering::Relaxed),
            successful_responses: self.successful_responses.load(Ordering::Relaxed),
            raw_bytes: self.raw_bytes.load(Ordering::Relaxed),
            sent_bytes: self.sent_bytes.load(Ordering::Relaxed),
            compression_verified: self.compression_verified.load(Ordering::Relaxed),
            websocket_verified: self.websocket_verified.load(Ordering::Relaxed),
            websocket_zstd_verified: self.websocket_zstd_verified.load(Ordering::Relaxed),
            websocket_handshakes: self.websocket_handshakes.load(Ordering::Relaxed),
            websocket_active: self.websocket_active.load(Ordering::Relaxed),
            websocket_failures: self.websocket_failures.load(Ordering::Relaxed),
            websocket_messages: self.websocket_messages.load(Ordering::Relaxed),
            websocket_raw_bytes: self.websocket_raw_bytes.load(Ordering::Relaxed),
            websocket_sent_bytes: self.websocket_sent_bytes.load(Ordering::Relaxed),
            http_fallbacks: self.http_fallbacks.load(Ordering::Relaxed),
            maintenance_cycles: self.maintenance_cycles.load(Ordering::Relaxed),
            maintenance_cycle_elapsed_ms: self.maintenance_cycle_elapsed_ms.load(Ordering::Relaxed),
            maintenance_probe_started: self.maintenance_probe_started.load(Ordering::Relaxed),
            maintenance_probe_completed: self.maintenance_probe_completed.load(Ordering::Relaxed),
            maintenance_probe_failed: self.maintenance_probe_failed.load(Ordering::Relaxed),
            maintenance_probe_timeouts: self.maintenance_probe_timeouts.load(Ordering::Relaxed),
            maintenance_slow_cycles: self.maintenance_slow_cycles.load(Ordering::Relaxed),
            maintenance_probe_max_concurrency: self
                .maintenance_probe_max_concurrency
                .load(Ordering::Relaxed),
            hybrid_ws: route_counts.hybrid_ws,
            hybrid_cold_start_http: route_counts.hybrid_cold_start_http,
            hybrid_recovery_http: route_counts.hybrid_recovery_http,
            hybrid_policy_http: route_counts.hybrid_policy_http,
            hybrid_capability_http: route_counts.hybrid_capability_http,
            hybrid_large_request_http: route_counts.hybrid_large_request_http,
            direct_http: route_counts.direct_http,
            compression_encode_count: compression.encode_count,
            compression_decode_count: compression.decode_count,
            compression_queue_wait_ms: compression.queue_wait_ms,
            compression_work_time_ms: compression.work_time_ms,
            compression_failures: compression.failures,
            compression_fast_path_count: compression.fast_path_count,
        }
    }

    #[cfg(test)]
    fn record_http(&self, record: HttpRequestMetric<'_>) {
        self.record_http_with_timing(record, None, None);
    }

    #[cfg(test)]
    fn record_http_with_timing(
        &self,
        record: HttpRequestMetric<'_>,
        first_token_ms: Option<u64>,
        duration_ms: Option<u64>,
    ) {
        self.record_http_with_timing_and_metadata(record, first_token_ms, duration_ms, None);
    }

    fn record_http_with_timing_and_metadata(
        &self,
        record: HttpRequestMetric<'_>,
        first_token_ms: Option<u64>,
        duration_ms: Option<u64>,
        metadata: Option<traffic::RequestMetadata>,
    ) {
        self.record_http_with_first_frame_timing_and_metadata(
            record,
            None,
            first_token_ms,
            duration_ms,
            metadata,
        );
    }

    fn record_http_with_first_frame_timing_and_metadata(
        &self,
        record: HttpRequestMetric<'_>,
        first_frame_ms: Option<u64>,
        first_token_ms: Option<u64>,
        duration_ms: Option<u64>,
        metadata: Option<traffic::RequestMetadata>,
    ) {
        let result = if record.status >= 400 {
            traffic::TrafficResult::Error
        } else {
            record.result
        };
        let hybrid_capacity_failure = record.route != traffic::TrafficRoute::DirectHttp
            && is_context_length_exceeded(record.status);
        self.requests.fetch_add(1, Ordering::Relaxed);
        if metadata.as_ref().is_none_or(|m| m.origin.is_none())
            && is_responses_path(record.path)
            && (200..300).contains(&record.status)
            && result != traffic::TrafficResult::Error
        {
            self.successful_responses.fetch_add(1, Ordering::Relaxed);
        }
        self.raw_bytes
            .fetch_add(record.raw_bytes as u64, Ordering::Relaxed);
        self.sent_bytes
            .fetch_add(record.sent_bytes as u64, Ordering::Relaxed);
        if record.compressed {
            self.compression_verified.store(true, Ordering::Relaxed);
        }
        if result == traffic::TrafficResult::Fallback {
            self.http_fallbacks.fetch_add(1, Ordering::Relaxed);
        }
        self.traffic.record_with_first_frame_timing_and_metadata(
            traffic::TrafficRecord {
                timestamp_ms: traffic::now_ms(),
                status: record.status,
                path: record.path,
                raw_bytes: record.raw_bytes as u64,
                sent_bytes: record.sent_bytes as u64,
                transport: traffic::TrafficTransport::Http,
                result,
                route: Some(record.route),
                failure_phase: hybrid_capacity_failure
                    .then_some(traffic::FailurePhase::HybridActive),
                failure_reason: record.failure_reason,
            },
            first_frame_ms,
            first_token_ms,
            duration_ms,
            metadata,
        );
    }

    pub(crate) fn reset_compression_verification(&self) {
        self.compression_verified.store(false, Ordering::Relaxed);
    }

    pub(crate) fn reset_websocket_verification(&self) {
        self.websocket_verified.store(false, Ordering::Relaxed);
        self.websocket_zstd_verified.store(false, Ordering::Relaxed);
        self.websocket_failures.store(0, Ordering::Relaxed);
    }

    fn record_websocket_connected(&self) {
        self.websocket_verified.store(true, Ordering::Relaxed);
        self.websocket_handshakes.fetch_add(1, Ordering::Relaxed);
        self.websocket_active.fetch_add(1, Ordering::Relaxed);
    }

    pub(super) fn record_maintenance_cycle(&self, elapsed: Duration, slow: bool) {
        self.maintenance_cycles.fetch_add(1, Ordering::Relaxed);
        if slow {
            self.maintenance_slow_cycles.fetch_add(1, Ordering::Relaxed);
        }
        let elapsed_ms = u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX);
        self.maintenance_cycle_elapsed_ms
            .fetch_add(elapsed_ms, Ordering::Relaxed);
    }

    pub(super) fn record_maintenance_probe_started(&self) {
        self.maintenance_probe_started
            .fetch_add(1, Ordering::Relaxed);
        #[cfg(test)]
        self.maintenance_probe_started_notify.notify_waiters();
        let active = self
            .maintenance_probe_active
            .fetch_add(1, Ordering::Relaxed)
            .saturating_add(1);
        self.maintenance_probe_max_concurrency
            .fetch_max(active, Ordering::Relaxed);
    }

    pub(super) fn record_maintenance_probe_completed(&self, failed: bool, timed_out: bool) {
        self.maintenance_probe_completed
            .fetch_add(1, Ordering::Relaxed);
        if failed {
            self.maintenance_probe_failed
                .fetch_add(1, Ordering::Relaxed);
        }
        if timed_out {
            self.maintenance_probe_timeouts
                .fetch_add(1, Ordering::Relaxed);
        }
        decrement_if_positive(&self.maintenance_probe_active);
    }

    fn record_websocket_closed(&self) {
        decrement_if_positive(&self.websocket_active);
    }

    fn record_websocket_failure(&self) {
        self.websocket_failures.fetch_add(1, Ordering::Relaxed);
    }

    fn record_websocket_error(&self, path: &str, status: u16) {
        self.record_websocket_failure();
        self.record_websocket_traffic(traffic::TrafficRecord {
            timestamp_ms: traffic::now_ms(),
            status,
            path,
            raw_bytes: 0,
            sent_bytes: 0,
            transport: traffic::TrafficTransport::Ws,
            result: traffic::TrafficResult::Error,
            route: None,
            failure_phase: None,
            failure_reason: None,
        });
    }

    fn record_websocket_diagnostic(
        &self,
        path: &str,
        status: u16,
        phase: traffic::FailurePhase,
        reason: &str,
    ) {
        self.record_websocket_failure();
        self.record_websocket_traffic(traffic::TrafficRecord {
            timestamp_ms: traffic::now_ms(),
            status,
            path,
            raw_bytes: 0,
            sent_bytes: 0,
            transport: traffic::TrafficTransport::Ws,
            result: traffic::TrafficResult::Error,
            route: Some(traffic::TrafficRoute::HybridWs),
            failure_phase: Some(phase),
            failure_reason: Some(reason),
        });
    }

    fn record_websocket_zstd_message(
        &self,
        path: &str,
        raw_bytes: usize,
        sent_bytes: usize,
        compressed: bool,
        route: Option<traffic::TrafficRoute>,
    ) {
        self.record_websocket_message(
            traffic::TrafficRecord {
                timestamp_ms: traffic::now_ms(),
                status: StatusCode::SWITCHING_PROTOCOLS.as_u16(),
                path,
                raw_bytes: raw_bytes as u64,
                sent_bytes: sent_bytes as u64,
                transport: traffic::TrafficTransport::Ws,
                result: traffic::TrafficResult::Success,
                route,
                failure_phase: None,
                failure_reason: None,
            },
            compressed,
        );
    }

    fn record_websocket_outcome(&self, record: traffic::TrafficRecord<'_>, compressed: bool) {
        self.record_websocket_outcome_with_timing(record, compressed, None, None);
    }

    fn record_websocket_outcome_with_timing(
        &self,
        record: traffic::TrafficRecord<'_>,
        compressed: bool,
        first_token_ms: Option<u64>,
        duration_ms: Option<u64>,
    ) {
        self.record_websocket_outcome_with_timing_and_metadata(
            record,
            compressed,
            first_token_ms,
            duration_ms,
            None,
        );
    }

    fn record_websocket_outcome_with_timing_and_metadata(
        &self,
        record: traffic::TrafficRecord<'_>,
        compressed: bool,
        first_token_ms: Option<u64>,
        duration_ms: Option<u64>,
        metadata: Option<traffic::RequestMetadata>,
    ) {
        self.record_websocket_outcome_with_first_frame_timing_and_metadata(
            record,
            compressed,
            None,
            first_token_ms,
            duration_ms,
            metadata,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn record_websocket_outcome_with_first_frame_timing_and_metadata(
        &self,
        record: traffic::TrafficRecord<'_>,
        compressed: bool,
        first_frame_ms: Option<u64>,
        first_token_ms: Option<u64>,
        duration_ms: Option<u64>,
        metadata: Option<traffic::RequestMetadata>,
    ) {
        if metadata.as_ref().is_none_or(|m| m.origin.is_none())
            && is_responses_path(record.path)
            && record.result == traffic::TrafficResult::Success
        {
            self.successful_responses.fetch_add(1, Ordering::Relaxed);
        }
        self.record_websocket_message_with_first_frame_timing_and_metadata(
            record,
            compressed,
            first_frame_ms,
            first_token_ms,
            duration_ms,
            metadata,
        );
    }

    fn record_websocket_message(&self, record: traffic::TrafficRecord<'_>, compressed: bool) {
        self.record_websocket_message_with_timing(record, compressed, None, None);
    }

    fn record_websocket_message_with_timing(
        &self,
        record: traffic::TrafficRecord<'_>,
        compressed: bool,
        first_token_ms: Option<u64>,
        duration_ms: Option<u64>,
    ) {
        self.record_websocket_message_with_timing_and_metadata(
            record,
            compressed,
            first_token_ms,
            duration_ms,
            None,
        );
    }

    fn record_websocket_message_with_timing_and_metadata(
        &self,
        record: traffic::TrafficRecord<'_>,
        compressed: bool,
        first_token_ms: Option<u64>,
        duration_ms: Option<u64>,
        metadata: Option<traffic::RequestMetadata>,
    ) {
        self.record_websocket_message_with_first_frame_timing_and_metadata(
            record,
            compressed,
            None,
            first_token_ms,
            duration_ms,
            metadata,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn record_websocket_message_with_first_frame_timing_and_metadata(
        &self,
        record: traffic::TrafficRecord<'_>,
        compressed: bool,
        first_frame_ms: Option<u64>,
        first_token_ms: Option<u64>,
        duration_ms: Option<u64>,
        metadata: Option<traffic::RequestMetadata>,
    ) {
        self.websocket_messages.fetch_add(1, Ordering::Relaxed);
        self.websocket_raw_bytes
            .fetch_add(record.raw_bytes, Ordering::Relaxed);
        self.websocket_sent_bytes
            .fetch_add(record.sent_bytes, Ordering::Relaxed);
        if compressed {
            self.websocket_zstd_verified.store(true, Ordering::Relaxed);
        }
        if record.result == traffic::TrafficResult::Error {
            self.record_websocket_failure();
        }
        if first_frame_ms.is_none() && first_token_ms.is_none() && duration_ms.is_none() {
            self.record_websocket_traffic_with_metadata(record, metadata);
        } else {
            self.record_websocket_traffic_with_first_frame_timing_and_metadata(
                record,
                first_frame_ms,
                first_token_ms,
                duration_ms,
                metadata,
            );
        }
    }

    fn record_websocket_traffic_with_metadata(
        &self,
        record: traffic::TrafficRecord<'_>,
        metadata: Option<traffic::RequestMetadata>,
    ) {
        self.traffic
            .record_with_timing_and_metadata(record, None, None, metadata);
        #[cfg(test)]
        self.traffic_recorded.notify_one();
    }

    fn record_websocket_traffic(&self, record: traffic::TrafficRecord<'_>) {
        self.traffic.record(record);
        #[cfg(test)]
        self.traffic_recorded.notify_one();
    }

    fn record_websocket_traffic_with_first_frame_timing_and_metadata(
        &self,
        record: traffic::TrafficRecord<'_>,
        first_frame_ms: Option<u64>,
        first_token_ms: Option<u64>,
        duration_ms: Option<u64>,
        metadata: Option<traffic::RequestMetadata>,
    ) {
        self.traffic.record_with_first_frame_timing_and_metadata(
            record,
            first_frame_ms,
            first_token_ms,
            duration_ms,
            metadata,
        );
        #[cfg(test)]
        self.traffic_recorded.notify_one();
    }

    pub(crate) fn traffic_snapshot(&self) -> traffic::TrafficSnapshot {
        self.traffic.snapshot()
    }

    #[cfg(test)]
    pub(crate) fn record_test_traffic(&self) {
        self.traffic.record(traffic::TrafficRecord {
            timestamp_ms: traffic::now_ms(),
            status: 200,
            path: "/test",
            raw_bytes: 10,
            sent_bytes: 5,
            transport: traffic::TrafficTransport::Http,
            result: traffic::TrafficResult::Success,
            route: None,
            failure_phase: None,
            failure_reason: None,
        });
    }

    #[cfg(test)]
    pub(crate) fn record_successful_response_for_test(&self) {
        self.record_http(HttpRequestMetric {
            path: "/v1/responses",
            status: StatusCode::OK.as_u16(),
            raw_bytes: 10,
            sent_bytes: 10,
            compressed: false,
            result: traffic::TrafficResult::Success,
            route: traffic::TrafficRoute::DirectHttp,
            failure_reason: None,
        });
    }

    #[cfg(test)]
    pub(crate) fn record_codex_response_for_test(
        &self,
        model: &str,
        binding: Option<&crate::routing::Binding>,
    ) {
        let mut metadata = traffic::RequestMetadata {
            agent: Some(crate::routing::Agent::Codex),
            model: Some(model.to_owned()),
            ..traffic::RequestMetadata::default()
        };
        if let Some(binding) = binding {
            metadata.assign(binding, "/v1/responses");
        }
        self.record_http_with_timing_and_metadata(
            HttpRequestMetric {
                path: "/v1/responses",
                status: StatusCode::OK.as_u16(),
                raw_bytes: 10,
                sent_bytes: 10,
                compressed: false,
                result: traffic::TrafficResult::Success,
                route: traffic::TrafficRoute::DirectHttp,
                failure_reason: None,
            },
            None,
            None,
            Some(metadata),
        );
    }

    #[cfg(test)]
    pub(crate) fn record_failed_response_for_test(&self) {
        self.record_http(HttpRequestMetric {
            path: "/v1/responses",
            status: StatusCode::BAD_GATEWAY.as_u16(),
            raw_bytes: 10,
            sent_bytes: 10,
            compressed: false,
            result: traffic::TrafficResult::Success,
            route: traffic::TrafficRoute::DirectHttp,
            failure_reason: None,
        });
    }
}

#[derive(Debug)]
pub(crate) struct ProxyHandle {
    pub(crate) images: Arc<crate::image_processing::Processor>,
    endpoint: String,
    hybrid_pool: hybrid_pool::HybridPool,
    shutdown: Option<oneshot::Sender<()>>,
    task: JoinHandle<()>,
    websocket_enabled: Arc<AtomicBool>,
    model_policy: Arc<model_policy::ModelPolicyStore>,
    capability_cache: Arc<transport_capability::CapabilityCache>,
    capability_probe: CapabilityProbe,
}

impl ProxyHandle {
    pub(crate) fn endpoint(&self) -> &str {
        &self.endpoint
    }

    pub(crate) async fn connection_snapshot(&self) -> ConnectionSnapshot {
        self.hybrid_pool.connection_snapshot().await
    }

    pub(crate) fn prewarm_state(&self) -> String {
        if !self.websocket_enabled.load(Ordering::Relaxed) {
            return "disabled".to_owned();
        }
        let statuses = self.current_capability_probe().cache.statuses();
        let policy = self.model_policy.reload();
        if !statuses.is_empty()
            && statuses.iter().all(|(model, status)| {
                status.transport == transport_capability::CapabilityTransport::HttpOnly
                    || policy.transport_for(Some(model)) == model_policy::Transport::Http
            })
        {
            "not_needed".to_owned()
        } else {
            "on_demand".to_owned()
        }
    }

    pub(crate) fn model_policy_status(&self) -> model_policy::ModelPolicyStatus {
        self.model_policy.status()
    }

    // Fast 暂停：恢复偏好读写时重新启用这些方法及 BTreeSet 导入。
    /*
    pub(crate) fn fast_models(&self) -> BTreeSet<String> {
        self.model_policy.fast_models()
    }

    pub(crate) fn set_model_fast(
        &self,
        slug: String,
        enabled: bool,
    ) -> Result<BTreeSet<String>, String> {
        if enabled && !self.capability_probe.enabled {
            return Err("Fast 模式仅适用于 AI Cove 上游".to_owned());
        }
        self.model_policy.set_fast(slug, enabled)
    }
    */

    pub(crate) fn update_model_policy(
        &self,
        update: model_policy::ModelPolicyUpdate,
    ) -> Result<model_policy::ModelPolicyStatus, String> {
        let status = self.model_policy.update(update)?;
        self.capability_cache.notify_changed();
        Ok(status)
    }

    pub(crate) fn capability_statuses(
        &self,
    ) -> std::collections::HashMap<String, CapabilityModelStatus> {
        self.current_capability_probe().cache.statuses()
    }

    pub(crate) fn binding_capabilities(
        &self,
        bindings: &[Arc<crate::routing::Binding>],
    ) -> HashMap<String, HashMap<String, CapabilityModelStatus>> {
        let probe = &self.capability_probe;
        let mut result = HashMap::new();
        for binding in bindings {
            let Some((cache, same_scope)) = probe.binding_context(&binding.version) else {
                continue;
            };
            let mut statuses = cache.statuses();
            if same_scope && probe.headers.contains_key(header::AUTHORIZATION) {
                for (model, status) in probe.cache.statuses() {
                    statuses.entry(model).or_insert(status);
                }
            }
            statuses.retain(|model, _| {
                binding.models.iter().any(|(id, api)| {
                    id == model && *api == crate::routing::ApiFormat::OpenAiResponses
                })
            });
            if !statuses.is_empty() {
                result.insert(binding.version.clone(), statuses);
            }
        }
        result
    }

    pub(crate) fn capability_changes(&self) -> tokio::sync::watch::Receiver<()> {
        self.capability_cache.subscribe()
    }

    pub(crate) fn capability_reason(&self) -> Option<String> {
        self.current_capability_probe().cache.reason()
    }

    pub(crate) fn refresh_capabilities(&self, models: &[String]) {
        self.current_capability_probe().refresh(models);
    }

    fn current_capability_probe(&self) -> CapabilityProbe {
        self.capability_probe.clone()
    }

    #[cfg(test)]
    pub(crate) fn set_capability_for_test(
        &self,
        model: &str,
        transport: transport_capability::CapabilityTransport,
    ) {
        self.capability_cache.set_for_test(model, transport);
    }

    #[cfg(test)]
    pub(crate) fn set_capability_for_auth_for_test(
        &self,
        model: &str,
        authorization: &'static str,
    ) {
        let mut headers = self.capability_probe.headers.clone();
        headers.insert(
            header::AUTHORIZATION,
            header::HeaderValue::from_static(authorization),
        );
        self.capability_probe
            .for_headers(&headers)
            .cache
            .set_for_test(model, transport_capability::CapabilityTransport::WebSocket);
    }

    pub(crate) async fn stop(mut self) {
        self.capability_probe.stop();
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(());
        }
        let _ = self.task.await;
    }
}

#[derive(Debug)]
pub(crate) enum ProxyError {
    Bind(std::io::Error),
    Client(reqwest::Error),
    WebSocketClient(String),
    HealthCheck,
}

impl fmt::Display for ProxyError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Bind(error) => write!(formatter, "无法绑定 Turbo 回环端口：{error}"),
            Self::Client(error) => write!(formatter, "无法创建 Turbo HTTP 客户端：{error}"),
            Self::WebSocketClient(error) => {
                write!(formatter, "无法创建 Turbo WebSocket 客户端：{error}")
            }
            Self::HealthCheck => write!(formatter, "Turbo 本地服务健康检查失败"),
        }
    }
}

impl std::error::Error for ProxyError {}

#[derive(Clone, Debug)]
struct ProxyState {
    registry: Arc<crate::routing::Registry>,
    binding: Option<Arc<crate::routing::Binding>>,
    images: Arc<crate::image_processing::Processor>,
    upstream: Url,
    compression_enabled: Arc<AtomicBool>,
    websocket_enabled: Arc<AtomicBool>,
    ai_cove_private_websocket_zstd: bool,
    metrics: Arc<Metrics>,
    client: reqwest::Client,
    websocket_client: WebSocketClient,
    hybrid_pool: hybrid_pool::HybridPool,
    model_policy: Arc<model_policy::ModelPolicyStore>,
    capability_cache: Arc<transport_capability::CapabilityCache>,
    capability_probe: CapabilityProbe,
}

type WebSocketClient = Client<HttpsConnector<HttpConnector>, Empty<Bytes>>;

// Keep the public binding version separate from the private credential scope.
type CapabilityContexts = HashMap<(String, String), Arc<transport_capability::CapabilityCache>>;

#[derive(Clone, Debug)]
struct CapabilityProbe {
    identity: String,
    enabled: bool,
    client: reqwest::Client,
    upstream: Url,
    headers: HeaderMap,
    cache: Arc<transport_capability::CapabilityCache>,
    snapshot_path: PathBuf,
    scope: String,
    snapshot_scope: String,
    persistence_stopped: Arc<Mutex<bool>>,
    scoped_caches: Arc<Mutex<CapabilityContexts>>,
}

impl CapabilityProbe {
    fn binding_context(
        &self,
        version: &str,
    ) -> Option<(Arc<transport_capability::CapabilityCache>, bool)> {
        let contexts = self
            .scoped_caches
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut matching = contexts.iter().filter(|((id, _), _)| id == version);
        let ((_, fingerprint), cache) = matching.next()?;
        // Do not mix capability results from different credentials.
        let context = matching
            .next()
            .is_none()
            .then(|| (Arc::clone(cache), fingerprint == &self.snapshot_scope));
        drop(contexts);
        context
    }

    fn for_headers(&self, headers: &HeaderMap) -> Self {
        if !self.enabled {
            return self.clone();
        }
        let fingerprint = transport_capability::scope_key(&self.upstream, headers);
        let scope = format!("{}{fingerprint}", self.identity);
        let key = (self.identity.clone(), fingerprint);
        let mut caches = self
            .scoped_caches
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut probe = self.clone();
        probe.scope = scope;
        probe.headers = headers.clone();
        if let Some(cache) = caches.get(&key) {
            probe.cache = Arc::clone(cache);
        } else {
            // ponytail: retain at most 32 credential contexts; excess contexts stay
            // conservatively HTTP until an unused context can be evicted.
            if caches.len() >= 32 {
                if let Some(key) = caches
                    .iter()
                    .find(|(key, cache)| {
                        !(key.0.is_empty() && key.1 == self.snapshot_scope)
                            && Arc::strong_count(cache) == 1
                    })
                    .map(|(key, _)| key.clone())
                {
                    caches.remove(&key);
                }
            }
            probe.cache = Arc::new(self.cache.new_context());
            if caches.len() < 32 {
                caches.insert(key, Arc::clone(&probe.cache));
            } else {
                probe.enabled = false;
            }
        }
        probe
    }
    fn stop(&self) {
        *self
            .persistence_stopped
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = true;
    }

    fn mark_websocket_unavailable(&self, model: &str) {
        let stopped = self
            .persistence_stopped
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if *stopped {
            return;
        }
        self.cache.mark_websocket_unavailable(model);
        if self.scope == self.snapshot_scope {
            let _ = transport_capability::persist_snapshot_for_scope(
                &self.snapshot_path,
                &self.cache.unavailable_snapshot(),
                &self.scope,
            );
        }
    }

    fn refresh(&self, models: &[String]) {
        self.refresh_with_demand(models, false);
    }

    fn refresh_for_request(&self, models: &[String]) {
        self.refresh_with_demand(models, true);
    }

    fn refresh_with_demand(&self, models: &[String], on_request: bool) {
        let mut models = models.to_vec();
        // The endpoint returns a complete batch snapshot; retain other known models
        // in that batch rather than turning a one-model refresh into a global downgrade.
        models.extend(self.cache.model_slugs());
        if !on_request {
            self.cache.exclude_unavailable(&mut models);
        }
        models.sort_unstable();
        models.dedup();
        if !self.enabled
            || *self
                .persistence_stopped
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
            || models.is_empty()
            || !(if on_request {
                models
                    .iter()
                    .any(|model| self.cache.needs_refresh_for(model))
            } else {
                self.cache.needs_refresh(&models)
            })
            || !self.cache.begin_refresh()
        {
            return;
        }
        let cache = Arc::clone(&self.cache);
        let client = self.client.clone();
        let upstream = self.upstream.clone();
        let headers = self.headers.clone();
        let snapshot_path = self.snapshot_path.clone();
        let scope = self.scope.clone();
        let persist = scope == self.snapshot_scope;
        let persistence_stopped = Arc::clone(&self.persistence_stopped);
        tokio::spawn(async move {
            let result = tokio::time::timeout(
                Duration::from_secs(5),
                transport_capability::fetch_batch(&client, &upstream, &headers, &models),
            )
            .await
            .map_or(Err("request_timeout"), |result| result);
            // Serialize the in-memory commit and atomic snapshot rename with negative
            // writes and stop. The network await above never holds this short lock.
            let stopped = persistence_stopped
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if *stopped {
                return;
            }
            match result {
                Ok(response) => {
                    let applied = if on_request {
                        cache.apply_for_request(&response, transport_capability::ttl())
                    } else {
                        cache.apply(&response, transport_capability::ttl())
                    };
                    if applied && persist {
                        let snapshot = cache.snapshot_response();
                        let _ = transport_capability::persist_snapshot_for_scope(
                            &snapshot_path,
                            &snapshot,
                            &scope,
                        );
                    }
                }
                Err(reason) => cache.mark_attempt(&models, Some(reason.to_owned())),
            }
        });
    }
}

#[cfg(test)]
pub(crate) async fn start_proxy(options: ProxyOptions) -> Result<ProxyHandle, ProxyError> {
    let policy = ModelPolicyStore::automatic(PathBuf::from("ai_cove_turbo_model_policy.json"));
    start_proxy_with_policy(options, policy, None).await
}

#[cfg(test)]
pub(crate) async fn start_proxy_with_policy(
    options: ProxyOptions,
    model_policy: ModelPolicyStore,
    codex_config_path: Option<std::path::PathBuf>,
) -> Result<ProxyHandle, ProxyError> {
    start_proxy_with_routes(options, model_policy, codex_config_path, Arc::default()).await
}

#[allow(clippy::too_many_lines)]
pub(crate) async fn start_proxy_with_routes(
    options: ProxyOptions,
    model_policy: ModelPolicyStore,
    codex_config_path: Option<std::path::PathBuf>,
    registry: Arc<crate::routing::Registry>,
) -> Result<ProxyHandle, ProxyError> {
    let listener = bind_loopback(options.listen_port).await?;
    let address = listener.local_addr().map_err(ProxyError::Bind)?;
    let endpoint = format!("http://{address}/v1");
    let websocket_connector = HttpsConnectorBuilder::new()
        .with_native_roots()
        .map_err(|error| ProxyError::WebSocketClient(error.to_string()))?
        .https_or_http()
        .enable_http1()
        .build();
    let mut private_tls_config = rustls::ClientConfig::builder()
        .with_native_roots()
        .map_err(|error| ProxyError::WebSocketClient(error.to_string()))?
        .with_no_client_auth();
    private_tls_config.resumption =
        rustls::client::Resumption::in_memory_sessions(PRIVATE_TLS_SESSION_CACHE_SIZE);
    let private_tls_config = PrivateTlsConfig::new(Arc::new(private_tls_config));
    let hybrid_pool =
        hybrid_pool::HybridPool::new(private_tls_config.clone(), Arc::clone(&options.metrics));
    let capability_snapshot_path = model_policy.path.parent().map_or_else(
        || PathBuf::from(transport_capability::CAPABILITY_SNAPSHOT_FILE),
        |parent| parent.join(transport_capability::CAPABILITY_SNAPSHOT_FILE),
    );
    let model_policy = Arc::new(model_policy);
    let mut startup_auth_headers = if options.ai_cove_private_websocket_zstd
        && let Some(path) = codex_config_path.as_deref()
    {
        if registry.has_key_store() {
            registry
                .local_headers(Some(crate::routing::Agent::Codex))
                .await
                .unwrap_or_default()
        } else {
            effective_auth_headers(Some(path)).await.unwrap_or_default()
        }
    } else {
        HeaderMap::new()
    };
    if options.ai_cove_private_websocket_zstd {
        startup_auth_headers.insert(
            HeaderName::from_static("x-ai-cove-client"),
            header::HeaderValue::from_static("turbo"),
        );
        startup_auth_headers.insert(
            HeaderName::from_static("x-ai-cove-client-version"),
            header::HeaderValue::from_static(turbo_client_version()),
        );
    }
    let capability_scope =
        transport_capability::scope_key(&options.upstream, &startup_auth_headers);
    let capability_cache = Arc::new(if options.ai_cove_private_websocket_zstd {
        transport_capability::CapabilityCache::load_for_scope(
            &capability_snapshot_path,
            &capability_scope,
        )
    } else {
        transport_capability::CapabilityCache::default()
    });
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(ProxyError::Client)?;
    let upstream = options.upstream;
    let capability_probe = CapabilityProbe {
        identity: String::new(),
        enabled: options.ai_cove_private_websocket_zstd,
        client: client.clone(),
        upstream: upstream.clone(),
        headers: startup_auth_headers,
        cache: Arc::clone(&capability_cache),
        snapshot_path: capability_snapshot_path.clone(),
        scope: capability_scope.clone(),
        snapshot_scope: capability_scope.clone(),
        persistence_stopped: Arc::new(Mutex::new(false)),
        scoped_caches: Arc::new(Mutex::new(HashMap::from([(
            (String::new(), capability_scope),
            Arc::clone(&capability_cache),
        )]))),
    };
    let images = Arc::new(crate::image_processing::Processor::default());
    let state = ProxyState {
        registry,
        binding: None,
        images: Arc::clone(&images),
        upstream,
        compression_enabled: options.compression_enabled,
        websocket_enabled: options.websocket_enabled,
        ai_cove_private_websocket_zstd: options.ai_cove_private_websocket_zstd,
        metrics: options.metrics,
        client,
        websocket_client: Client::builder(TokioExecutor::new()).build(websocket_connector),
        hybrid_pool: hybrid_pool.clone(),
        model_policy: Arc::clone(&model_policy),
        capability_cache: Arc::clone(&capability_cache),
        capability_probe: capability_probe.clone(),
    };
    let websocket_enabled = Arc::clone(&state.websocket_enabled);
    let app = Router::new()
        .route("/healthz", get(health))
        .fallback(proxy_request)
        .with_state(state);
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let task = tokio::spawn(async move {
        let server = axum::serve(listener, app).with_graceful_shutdown(async move {
            let _ = shutdown_rx.await;
        });
        let _ = server.await;
    });

    if let Err(error) = wait_for_health(address).await {
        let _ = shutdown_tx.send(());
        let _ = task.await;
        return Err(error);
    }

    Ok(ProxyHandle {
        images,
        endpoint,
        hybrid_pool,
        shutdown: Some(shutdown_tx),
        task,
        websocket_enabled,
        model_policy,
        capability_cache,
        capability_probe,
    })
}

async fn bind_loopback(port: u16) -> Result<TcpListener, ProxyError> {
    TcpListener::bind((Ipv4Addr::LOCALHOST, port))
        .await
        .map_err(ProxyError::Bind)
}

async fn wait_for_health(address: SocketAddr) -> Result<(), ProxyError> {
    let health_url = format!("http://{address}/healthz");
    let client = reqwest::Client::new();
    for _ in 0..20 {
        match client.get(&health_url).send().await {
            Ok(response) if response.status().is_success() => return Ok(()),
            _ => tokio::time::sleep(Duration::from_millis(10)).await,
        }
    }
    Err(ProxyError::HealthCheck)
}

async fn health() -> impl IntoResponse {
    (
        StatusCode::OK,
        axum::Json(serde_json::json!({ "ok": true })),
    )
}

impl ProxyState {
    fn is_cove(&self) -> bool {
        #[cfg(test)]
        if self.ai_cove_private_websocket_zstd && self.upstream.host_str() == Some("127.0.0.1") {
            return true;
        }
        self.upstream.as_str() == crate::config::AI_COVE_UPSTREAM
            || crate::routing::is_cove_address(self.upstream.as_str())
    }

    fn may_prepare_images(&self, body: &[u8]) -> bool {
        self.ai_cove_private_websocket_zstd
            && self.compression_enabled.load(Ordering::Relaxed)
            && crate::image_processing::may_have_inline_image(body)
    }

    async fn prepare_images(
        &self,
        body: Bytes,
        headers: &HeaderMap,
        model: Option<&str>,
    ) -> Result<(Bytes, Option<crate::image_processing::Report>), String> {
        let scope = self.capability_probe.for_headers(headers);
        let webp = model.is_none_or(|model| scope.cache.image_webp(model));
        self.images.prepare(body, scope.scope, webp).await
    }
}

#[derive(Clone, Debug)]
struct CompressionFailure(String);

impl CompressionFailure {
    fn new(reason: &str) -> Self {
        Self(format!("本地压缩失败，未发送请求。{reason}"))
    }
}

async fn proxy_request(
    State(mut state): State<ProxyState>,
    mut request: AxumRequest,
) -> Response<Body> {
    // This log label belongs to Turbo. Never trust a client-supplied value.
    request.headers_mut().remove(AGENT_HEADER);
    if let Err((status, message)) = bindings::resolve(&mut state, &mut request) {
        return json_error(status, message);
    }
    if let Some(binding) = &state.binding {
        let Ok(headers) = binding.authorize().await else {
            return json_error(
                StatusCode::UNAUTHORIZED,
                if cfg!(target_os = "macos") {
                    "Turbo 无法读取已保存的密钥，请检查智能体专属密钥、全局密钥和本机密钥文件。"
                } else {
                    "Turbo 无法读取已保存的密钥，请检查智能体专属密钥、全局密钥和系统凭据库。"
                },
            );
        };
        request.headers_mut().extend(headers);
    }
    if let Some(binding) = &state.binding
        && !binding.native
        && request.method() == Method::GET
        && request.uri().path() == "/v1beta/models"
    {
        return axum::Json(serde_json::json!({"models":binding.genai_models})).into_response();
    }
    if let Some(binding) = &state.binding
        && !binding.native
        && request.method() == Method::GET
        && request.uri().path() == "/v1/models"
    {
        let models = binding
            .models
            .iter()
            .map(|(id, _)| serde_json::json!({"id":id,"object":"model","owned_by":"turbo"}))
            .collect::<Vec<_>>();
        return axum::Json(serde_json::json!({"object":"list","data":models})).into_response();
    }
    request
        .headers_mut()
        .remove(crate::image_processing::HEADER);
    if state.binding.is_none() || state.ai_cove_private_websocket_zstd {
        request.headers_mut().insert(
            HeaderName::from_static("x-ai-cove-client"),
            header::HeaderValue::from_static("turbo"),
        );
        request.headers_mut().insert(
            HeaderName::from_static("x-ai-cove-client-version"),
            header::HeaderValue::from_static(turbo_client_version()),
        );
    }
    let websocket = is_websocket_upgrade(request.headers());
    if state.is_cove() {
        let agent = state
            .binding
            .as_ref()
            .map(|binding| binding.agent)
            .or_else(|| traffic::path_agent(request.uri().path()))
            .or_else(|| {
                websocket
                    .then(|| traffic::header_agent(request.headers()))
                    .flatten()
            });
        if websocket
            && state.binding.is_none()
            && state.registry.has_key_store()
            && !state.ai_cove_private_websocket_zstd
        {
            match state.registry.local_headers(agent).await {
                Ok(headers) => request.headers_mut().extend(headers),
                Err(message) => return json_error(StatusCode::UNAUTHORIZED, message),
            }
        }
        if let Some(agent) = agent {
            request.headers_mut().insert(
                AGENT_HEADER,
                header::HeaderValue::from_static(agent.turbo_agent_id()),
            );
        }
    }
    if websocket {
        return proxy_websocket(state, &mut request).await;
    }
    proxy_http(state, request, HttpTraffic::DIRECT).await
}

fn record_http_without_stream(
    metrics: &Metrics,
    started_at: Instant,
    record: HttpRequestMetric<'_>,
    metadata: Option<traffic::RequestMetadata>,
) {
    metrics.record_http_with_timing_and_metadata(
        record,
        None,
        Some(timing::elapsed_ms(started_at, Instant::now())),
        metadata,
    );
}

fn copy_http_response_headers(response: &mut Response<Body>, headers: &HeaderMap) {
    let hop_by_hop = hop_by_hop_headers(headers);
    for (name, value) in headers {
        if !hop_by_hop.contains(name) {
            response.headers_mut().append(name, value.clone());
        }
    }
}

fn streaming_http_response(
    upstream_response: reqwest::Response,
    timing: HttpTiming,
) -> Response<Body> {
    let status = upstream_response.status();
    let mut response_headers = upstream_response.headers().clone();
    // A fixed Content-Length lets Hyper stop polling after the last data frame.
    // For a managed stream, poll EOF to verify completion and bind continuation IDs.
    if timing.managed() {
        response_headers.remove(header::CONTENT_LENGTH);
    }
    let stream = instrument_http_stream(upstream_response.bytes_stream(), timing);
    let mut response = Response::new(Body::from_stream(stream));
    *response.status_mut() = status;
    copy_http_response_headers(&mut response, &response_headers);
    response
}

async fn proxy_http(
    state: ProxyState,
    request: AxumRequest,
    traffic: HttpTraffic,
) -> Response<Body> {
    proxy_http_with_control(state, request, traffic, None).await
}

#[allow(clippy::too_many_lines)]
async fn proxy_http_with_control(
    state: ProxyState,
    request: AxumRequest,
    traffic: HttpTraffic,
    control: Option<Arc<HttpTimingControl>>,
) -> Response<Body> {
    let started_at = Instant::now();
    let (mut parts, body) = request.into_parts();
    let path = parts.uri.path().to_owned();
    let raw_body = match request_body::read(body).await {
        Ok(body) => body,
        Err(error) => {
            let mut metadata = traffic::request_metadata(&parts.headers, &[]);
            if let Some(binding) = &state.binding {
                metadata.assign(binding, &path);
            }
            metadata.failure_stage = Some(network_diagnostics::FailureStage::LocalRequestBody);
            record_http_without_stream(
                &state.metrics,
                started_at,
                HttpRequestMetric {
                    path: &path,
                    status: error.status.as_u16(),
                    raw_bytes: error.received,
                    sent_bytes: 0,
                    compressed: false,
                    result: traffic.result,
                    route: traffic.route,
                    failure_reason: Some(error.message),
                },
                Some(metadata),
            );
            let body = axum::Json(serde_json::json!({"error": {
                "code": error.code, "message": error.message, "received_bytes": error.received,
            }}));
            return (error.status, body).into_response();
        }
    };
    let raw_len = raw_body.len();
    let mut metadata = traffic::request_metadata(&parts.headers, &raw_body);
    if state.binding.is_none()
        && traffic.route == traffic::TrafficRoute::DirectHttp
        && state.registry.has_key_store()
    {
        metadata.agent = traffic::path_agent(&path).or(metadata.agent);
        match state.registry.local_headers(metadata.agent).await {
            Ok(headers) => parts.headers.extend(headers),
            Err(message) => {
                record_http_without_stream(
                    &state.metrics,
                    started_at,
                    HttpRequestMetric {
                        path: &path,
                        status: StatusCode::UNAUTHORIZED.as_u16(),
                        raw_bytes: raw_len,
                        sent_bytes: 0,
                        compressed: false,
                        result: traffic::TrafficResult::Error,
                        route: traffic.route,
                        failure_reason: Some(message),
                    },
                    Some(metadata),
                );
                return json_error(StatusCode::UNAUTHORIZED, message);
            }
        }
    }
    if traffic.route == traffic::TrafficRoute::DirectHttp
        && let Err((status, message)) =
            bindings::validate(&state, &path, &mut metadata.model, &raw_body)
    {
        return json_error(status, message);
    }
    if let Some(binding) = &state.binding {
        metadata.assign(binding, &path);
        if traffic.route == traffic::TrafficRoute::DirectHttp
            && state.capability_probe.enabled
            && binding.source.is_preset()
            && is_responses_path(&path)
            && state.capability_probe.upstream == state.upstream
            && parts
                .headers
                .get(header::AUTHORIZATION)
                .and_then(|h| h.to_str().ok())
                .is_some_and(|h| h.starts_with("Bearer "))
            && let Some(model) = metadata.model.as_ref()
        {
            state
                .capability_probe
                .for_headers(&parts.headers)
                .refresh_for_request(std::slice::from_ref(model));
        }
    } else {
        state.metrics.observe_session_name_hint(&metadata);
    }
    let enhanced = state.binding.is_none() || state.ai_cove_private_websocket_zstd;
    let normalized = (enhanced && is_responses_path(&path))
        .then(|| gemini_history::normalize_gemini_function_history(&raw_body))
        .flatten();
    let raw_body = normalized.map_or(raw_body, Bytes::from);
    let repaired = (enhanced && is_responses_path(&path))
        .then(|| deepseek_history::repair_deepseek_tool_history(&raw_body, &[]))
        .flatten();
    let raw_body = repaired.map_or(raw_body, Bytes::from);
    let is_json = is_compressible_json(&parts.method, &parts.headers);
    // Fast 暂停：平台再次需要且上游支持时恢复 HTTP 请求改写。
    /*
    // Hybrid HTTP already carries the tier selected when its WebSocket frame arrived.
    let prioritised = (state.ai_cove_private_websocket_zstd
        && traffic.route == traffic::TrafficRoute::DirectHttp
        && is_responses_path(&path)
        && is_json)
        .then(|| state.model_policy.apply_fast(&raw_body, None))
        .flatten();
    let raw_body = prioritised.map_or(raw_body, Bytes::from);
    */
    let compression_failure = |reason: &str, metadata| {
        let error = CompressionFailure::new(reason);
        let status = StatusCode::UNPROCESSABLE_ENTITY;
        record_http_without_stream(
            &state.metrics,
            started_at,
            HttpRequestMetric {
                path: &path,
                status: status.as_u16(),
                raw_bytes: raw_len,
                sent_bytes: 0,
                compressed: false,
                result: traffic.result,
                route: traffic.route,
                failure_reason: Some(&error.0),
            },
            Some(metadata),
        );
        let body = axum::Json(
            serde_json::json!({"error":{"code":"compression_failed", "message":error.0}}),
        );
        (status, axum::Extension(error), body).into_response()
    };
    let (raw_body, report) = if is_json
        && (is_responses_path(&path) || path == "/v1/responses/compact")
        && state.may_prepare_images(&raw_body)
    {
        match state
            .prepare_images(raw_body, &parts.headers, metadata.model.as_deref())
            .await
        {
            Ok(prepared) => prepared,
            Err(reason) => return compression_failure(&reason, metadata),
        }
    } else {
        (raw_body, None)
    };
    let marker = report
        .as_ref()
        .and_then(crate::image_processing::Report::marker);
    metadata.image_compression = report;
    metadata.body_bytes = Some(raw_body.len());
    let should_compress = enhanced && state.compression_enabled.load(Ordering::Relaxed) && is_json;
    let (outbound_body, compressed) = if should_compress {
        match CompressionScheduler::shared()
            .encode_http(raw_body.clone())
            .await
        {
            Ok(Some(compressed)) => (compressed, true),
            Ok(None) => (raw_body, false),
            Err(()) => return compression_failure("HTTP 请求体编码失败", metadata),
        }
    } else {
        (raw_body, false)
    };
    metadata.compressed = Some(compressed);
    let target = resolve_target(&state.upstream, &parts.uri);
    let mut upstream_request = state.client.request(parts.method.clone(), target.clone());
    if let Some(marker) = marker {
        upstream_request = upstream_request.header(crate::image_processing::HEADER, marker)
    }
    let hop_by_hop = hop_by_hop_headers(&parts.headers);
    for (name, value) in &parts.headers {
        if !hop_by_hop.contains(name) && *name != header::HOST && *name != header::CONTENT_LENGTH {
            upstream_request = upstream_request.header(name, value);
        }
    }
    if !parts.headers.contains_key(AGENT_HEADER)
        && let Some(agent) = metadata.agent
        && state.is_cove()
    {
        upstream_request = upstream_request.header(AGENT_HEADER, agent.turbo_agent_id());
    }
    if compressed {
        upstream_request = upstream_request.header(header::CONTENT_ENCODING, "zstd");
    }
    let sent_len = outbound_body.len();
    let upstream_response = match upstream_request.body(outbound_body).send().await {
        Ok(response) => response,
        Err(error) => {
            let failure_stage = network_diagnostics::classify_request_error(&error, &target).await;
            record_http_without_stream(
                &state.metrics,
                started_at,
                HttpRequestMetric {
                    path: &path,
                    status: StatusCode::BAD_GATEWAY.as_u16(),
                    raw_bytes: raw_len,
                    sent_bytes: sent_len,
                    compressed: false,
                    result: traffic.result,
                    route: traffic.route,
                    failure_reason: Some(network_diagnostics::failure_reason(failure_stage)),
                },
                Some(metadata.clone()),
            );
            return json_error(StatusCode::BAD_GATEWAY, "upstream request failed");
        }
    };
    metadata.platform_request_id = upstream_response
        .headers()
        .get("x-oneapi-request-id")
        .and_then(|v| v.to_str().ok())
        .filter(|v| v.len() <= 128)
        .map(str::to_owned);
    let status = upstream_response.status();
    let mut timing = HttpTiming::new(HttpTimingInput {
        metrics: Arc::clone(&state.metrics),
        started_at,
        path,
        status: status.as_u16(),
        raw_bytes: u64::try_from(raw_len).unwrap_or(u64::MAX),
        sent_bytes: u64::try_from(sent_len).unwrap_or(u64::MAX),
        compressed,
        traffic,
        failure_reason: if is_context_length_exceeded(status.as_u16()) {
            Some("HTTP upstream returned status 413".to_owned())
        } else if status >= StatusCode::BAD_REQUEST {
            Some(format!("HTTP upstream returned status {status}"))
        } else {
            None
        },
        control,
    });
    timing.set_metadata(metadata);
    timing.set_binding(state.binding);
    timing.set_content_type(
        upstream_response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default(),
    );
    streaming_http_response(upstream_response, timing)
}

async fn proxy_websocket(state: ProxyState, request: &mut AxumRequest) -> Response<Body> {
    let path = request.uri().path().to_owned();
    if !state.websocket_enabled.load(Ordering::Relaxed) {
        state
            .metrics
            .record_websocket_error(&path, StatusCode::SERVICE_UNAVAILABLE.as_u16());
        return json_error(StatusCode::SERVICE_UNAVAILABLE, "websocket disabled");
    }
    let target = resolve_target(&state.upstream, request.uri());
    if state.ai_cove_private_websocket_zstd {
        let Ok(response) = client_upgrade_response(request.headers()) else {
            state
                .metrics
                .record_websocket_error(&path, StatusCode::BAD_REQUEST.as_u16());
            return json_error(StatusCode::BAD_REQUEST, "invalid websocket handshake");
        };
        hybrid::spawn(state, request, target, path);
        return response;
    }
    let Ok(target_uri) = target.as_str().parse() else {
        state
            .metrics
            .record_websocket_error(&path, StatusCode::BAD_GATEWAY.as_u16());
        return json_error(StatusCode::BAD_GATEWAY, "invalid websocket upstream");
    };
    let client_upgrade = hyper::upgrade::on(&mut *request);
    let outbound = build_websocket_request(request.method().clone(), request.headers(), target_uri);
    let Ok(mut upstream_response) = state.websocket_client.request(outbound).await else {
        state
            .metrics
            .record_websocket_error(&path, StatusCode::BAD_GATEWAY.as_u16());
        return json_error(StatusCode::BAD_GATEWAY, "websocket upstream failed");
    };
    if upstream_response.status() != StatusCode::SWITCHING_PROTOCOLS {
        state
            .metrics
            .record_websocket_error(&path, upstream_response.status().as_u16());
        let (parts, body) = upstream_response.into_parts();
        return Response::from_parts(parts, Body::new(body));
    }
    let upstream_upgrade = hyper::upgrade::on(&mut upstream_response);
    let mut response = Response::new(Body::empty());
    *response.status_mut() = upstream_response.status();
    *response.headers_mut() = upstream_response.headers().clone();
    let metrics = Arc::clone(&state.metrics);
    tokio::spawn(async move {
        let (Ok(client), Ok(upstream)) = tokio::join!(client_upgrade, upstream_upgrade) else {
            metrics.record_websocket_error(&path, StatusCode::INTERNAL_SERVER_ERROR.as_u16());
            return;
        };
        metrics.record_websocket_connected();
        let mut client = TokioIo::new(client);
        let mut upstream = TokioIo::new(upstream);
        match copy_bidirectional(&mut client, &mut upstream).await {
            Ok((client_to_upstream, _)) => {
                metrics.record_websocket_traffic(traffic::TrafficRecord {
                    timestamp_ms: traffic::now_ms(),
                    status: StatusCode::SWITCHING_PROTOCOLS.as_u16(),
                    path: &path,
                    raw_bytes: client_to_upstream,
                    sent_bytes: client_to_upstream,
                    transport: traffic::TrafficTransport::Ws,
                    result: traffic::TrafficResult::Success,
                    route: None,
                    failure_phase: None,
                    failure_reason: None,
                });
            }
            Err(_) => metrics.record_websocket_error(&path, 1011),
        }
        metrics.record_websocket_closed();
    });
    response
}

fn is_websocket_upgrade(headers: &HeaderMap) -> bool {
    let websocket = headers
        .get(header::UPGRADE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.eq_ignore_ascii_case("websocket"));
    let connection_upgrade = headers
        .get(header::CONNECTION)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| {
            value
                .split(',')
                .any(|token| token.trim().eq_ignore_ascii_case("upgrade"))
        });
    websocket && connection_upgrade
}

fn build_websocket_request(
    method: Method,
    headers: &HeaderMap,
    target_uri: Uri,
) -> axum::http::Request<Empty<Bytes>> {
    let mut outbound = axum::http::Request::new(Empty::<Bytes>::new());
    *outbound.method_mut() = method;
    *outbound.uri_mut() = target_uri;
    *outbound.version_mut() = Version::HTTP_11;
    let hop_by_hop = hop_by_hop_headers(headers);
    for (name, value) in headers {
        if !hop_by_hop.contains(name) && *name != header::HOST && *name != header::CONTENT_LENGTH {
            outbound.headers_mut().append(name, value.clone());
        }
    }
    outbound.headers_mut().insert(
        header::CONNECTION,
        header::HeaderValue::from_static("upgrade"),
    );
    outbound.headers_mut().insert(
        header::UPGRADE,
        header::HeaderValue::from_static("websocket"),
    );
    outbound
}

fn is_compressible_json(method: &Method, headers: &HeaderMap) -> bool {
    if method != Method::POST || headers.contains_key(header::CONTENT_ENCODING) {
        return false;
    }
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .is_some_and(|value| value.trim().eq_ignore_ascii_case("application/json"))
}

#[cfg(test)]
pub(crate) async fn measure_http_encoding(body: Bytes) -> Result<Option<Bytes>, ()> {
    CompressionScheduler::shared().encode_http(body).await
}

#[cfg(test)]
pub(crate) async fn measure_private_encoding(
    payload: Vec<u8>,
    original_binary: bool,
) -> Result<Vec<u8>, String> {
    encode_private_message_async(payload, original_binary)
        .await
        .map(|encoded| encoded.bytes)
        .map_err(|error| error.to_string())
}

fn resolve_target(upstream: &Url, uri: &axum::http::Uri) -> Url {
    let mut target = upstream.clone();
    let upstream_path = upstream.path().trim_end_matches('/');
    let incoming_path = canonical_request_path(uri.path());
    let target_path = if upstream_path.is_empty() || upstream_path == "/" {
        incoming_path.to_owned()
    } else if let Some(suffix) = incoming_path.strip_prefix("/v1") {
        format!("{upstream_path}{suffix}")
    } else {
        incoming_path.to_owned()
    };
    target.set_path(&target_path);
    target.set_query(uri.query());
    target
}

fn canonical_request_path(path: &str) -> &str {
    match path {
        "/v1/codex/responses" | "/codex/responses" => "/v1/responses",
        _ => path,
    }
}

fn is_responses_path(path: &str) -> bool {
    canonical_request_path(path) == "/v1/responses"
}

fn hop_by_hop_headers(headers: &HeaderMap) -> HashSet<HeaderName> {
    let mut names = HOP_BY_HOP_HEADERS
        .iter()
        .filter_map(|name| HeaderName::from_bytes(name.as_bytes()).ok())
        .collect::<HashSet<_>>();
    if let Some(connection) = headers
        .get(header::CONNECTION)
        .and_then(|value| value.to_str().ok())
    {
        for name in connection
            .split(',')
            .map(str::trim)
            .filter(|name| !name.is_empty())
        {
            // Connection tokens supplied by the client cannot suppress Turbo's own label.
            if !name.eq_ignore_ascii_case(AGENT_HEADER)
                && let Ok(header_name) = HeaderName::from_bytes(name.as_bytes())
            {
                names.insert(header_name);
            }
        }
    }
    names
}

fn json_error(status: StatusCode, message: &str) -> Response<Body> {
    let body = serde_json::json!({ "error": message }).to_string();
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = status;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        header::HeaderValue::from_static("application/json; charset=utf-8"),
    );
    response
}

#[cfg(test)]
mod tests {
    use std::{
        convert::Infallible,
        error::Error,
        io::Cursor,
        process::{Command, Stdio},
        sync::Arc,
        time::Duration,
    };

    use axum::{
        Router,
        body::{Body, Bytes},
        extract::{OriginalUri, State},
        http::{HeaderMap, StatusCode},
        response::Response,
        routing::{get, post},
    };
    use futures_util::{SinkExt, StreamExt};
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::{TcpListener, TcpStream},
        sync::{Mutex, oneshot},
    };
    use tokio_tungstenite::{
        WebSocketStream, connect_async,
        tungstenite::{
            client::IntoClientRequest,
            handshake::derive_accept_key,
            protocol::{
                Message as WebSocketMessage, Role,
                frame::{
                    Frame,
                    coding::{CloseCode, Data, OpCode},
                },
            },
        },
    };
    use url::Url;

    use super::*;

    type CapturedRequest = Arc<Mutex<Option<(HeaderMap, Bytes)>>>;
    type CapturedTarget = Arc<Mutex<Option<(String, HeaderMap, Bytes)>>>;
    type CapturedPrivateMessage = (Vec<u8>, bool, bool);
    type CapturedPrivateMessages = (CapturedPrivateMessage, CapturedPrivateMessage);

    #[test]
    fn active_counters_stop_at_zero_on_duplicate_completion() {
        let metrics = Metrics::default();
        for _ in 0..2 {
            metrics.record_websocket_connected();
            metrics.record_maintenance_probe_started();
        }
        for expected in [1, 0, 0] {
            metrics.record_websocket_closed();
            metrics.record_maintenance_probe_completed(false, false);
            assert_eq!(metrics.websocket_active.load(Ordering::Relaxed), expected);
            assert_eq!(
                metrics.maintenance_probe_active.load(Ordering::Relaxed),
                expected
            );
        }
    }

    #[test]
    fn http_timing_records_first_output_and_total_duration() -> Result<(), Box<dyn Error>> {
        let metrics = Arc::new(Metrics::default());
        let mut timing = HttpTiming::new(HttpTimingInput {
            metrics: Arc::clone(&metrics),
            started_at: Instant::now(),
            path: "/v1/responses".to_owned(),
            status: StatusCode::OK.as_u16(),
            raw_bytes: 100,
            sent_bytes: 50,
            compressed: true,
            traffic: HttpTraffic::DIRECT,
            failure_reason: None,
            control: None,
        });

        timing.observe(
            br#"data: {"type":"response.created","response":{"output":[]}}

data: {"type":"response.output_text.delta","delta":"hi"}

"#,
        );
        timing.finish();

        let event = serde_json::to_value(
            metrics
                .traffic_snapshot()
                .recent_requests
                .into_iter()
                .next()
                .ok_or("timed HTTP event missing")?,
        )?;
        assert!(
            event
                .get("firstTokenMs")
                .and_then(serde_json::Value::as_u64)
                .is_some()
        );
        assert!(
            event
                .get("firstFrameMs")
                .and_then(serde_json::Value::as_u64)
                .is_some()
        );
        assert!(
            event
                .get("durationMs")
                .and_then(serde_json::Value::as_u64)
                .is_some()
        );
        Ok(())
    }

    #[test]
    fn http_timing_does_not_treat_non_responses_payloads_as_first_tokens() {
        let metrics = Arc::new(Metrics::default());
        let mut timing = HttpTiming::new(HttpTimingInput {
            metrics: Arc::clone(&metrics),
            started_at: Instant::now(),
            path: "/v1/files".to_owned(),
            status: StatusCode::OK.as_u16(),
            raw_bytes: 10,
            sent_bytes: 10,
            compressed: false,
            traffic: HttpTraffic::DIRECT,
            failure_reason: None,
            control: None,
        });
        timing.observe(br#"{"type":"response.output_text.delta"}"#);
        timing.finish();

        let event = metrics
            .traffic_snapshot()
            .recent_requests
            .into_iter()
            .next()
            .expect("non-responses event missing");
        let event = serde_json::to_value(event).expect("event must serialize");
        assert!(event.get("firstTokenMs").is_none());
        assert!(event.get("durationMs").is_some());
    }

    #[test]
    fn http_timing_requires_a_complete_valid_json_sse_event() {
        let metrics = Arc::new(Metrics::default());
        let mut timing = HttpTiming::new(HttpTimingInput {
            metrics: Arc::clone(&metrics),
            started_at: Instant::now(),
            path: "/v1/responses".to_owned(),
            status: StatusCode::OK.as_u16(),
            raw_bytes: 10,
            sent_bytes: 10,
            compressed: false,
            traffic: HttpTraffic::DIRECT,
            failure_reason: None,
            control: None,
        });
        timing.observe(b"data: not-json\n\ndata: {\"event\":\"metadata\"}\n\n");
        timing.finish();

        let event = serde_json::to_value(
            metrics
                .traffic_snapshot()
                .recent_requests
                .into_iter()
                .next()
                .expect("response event missing"),
        )
        .expect("event must serialize");
        assert!(event.get("firstFrameMs").is_none());
        assert!(event.get("firstTokenMs").is_none());
    }

    #[test]
    fn http_timing_records_stream_failure_with_error_status() -> Result<(), Box<dyn Error>> {
        let metrics = Arc::new(Metrics::default());
        let mut timing = HttpTiming::new(HttpTimingInput {
            metrics: Arc::clone(&metrics),
            started_at: Instant::now(),
            path: "/v1/responses".to_owned(),
            status: StatusCode::OK.as_u16(),
            raw_bytes: 10,
            sent_bytes: 10,
            compressed: false,
            traffic: HttpTraffic::DIRECT,
            failure_reason: None,
            control: None,
        });
        timing.finish_stream_error();

        let event = serde_json::to_value(
            metrics
                .traffic_snapshot()
                .recent_requests
                .into_iter()
                .next()
                .ok_or("stream failure event missing")?,
        )?;
        assert_eq!(event.get("status"), Some(&serde_json::json!(502)));
        assert_eq!(event.get("result"), Some(&serde_json::json!("error")));
        assert_eq!(event.get("failureStage"), Some(&serde_json::json!("read")));
        assert!(event.get("durationMs").is_some());
        Ok(())
    }

    #[test]
    fn controlled_http_timing_records_incomplete_stream_as_error() -> Result<(), Box<dyn Error>> {
        let metrics = Arc::new(Metrics::default());
        let control = Arc::new(HttpTimingControl::default());
        let mut timing = HttpTiming::new(HttpTimingInput {
            metrics: Arc::clone(&metrics),
            started_at: Instant::now(),
            path: "/v1/responses".to_owned(),
            status: StatusCode::OK.as_u16(),
            raw_bytes: 10,
            sent_bytes: 10,
            compressed: false,
            traffic: HttpTraffic::DIRECT,
            failure_reason: None,
            control: Some(Arc::clone(&control)),
        });
        control.fail_stream();
        timing.finish();

        let event = serde_json::to_value(
            metrics
                .traffic_snapshot()
                .recent_requests
                .into_iter()
                .next()
                .ok_or("incomplete stream event missing")?,
        )?;
        assert_eq!(event.get("status"), Some(&serde_json::json!(502)));
        assert_eq!(event.get("result"), Some(&serde_json::json!("error")));
        assert_eq!(
            event.get("failureReason"),
            Some(&serde_json::json!(
                "HTTP stream ended before terminal response event"
            ))
        );
        Ok(())
    }

    #[test]
    fn controlled_http_timing_records_read_error_as_error() -> Result<(), Box<dyn Error>> {
        let metrics = Arc::new(Metrics::default());
        let control = Arc::new(HttpTimingControl::default());
        let mut timing = HttpTiming::new(HttpTimingInput {
            metrics: Arc::clone(&metrics),
            started_at: Instant::now(),
            path: "/v1/responses".to_owned(),
            status: StatusCode::OK.as_u16(),
            raw_bytes: 10,
            sent_bytes: 10,
            compressed: false,
            traffic: HttpTraffic::DIRECT,
            failure_reason: None,
            control: Some(Arc::clone(&control)),
        });
        control.fail_stream_error();
        timing.finish();

        let event = serde_json::to_value(
            metrics
                .traffic_snapshot()
                .recent_requests
                .into_iter()
                .next()
                .ok_or("controlled read error event missing")?,
        )?;
        assert_eq!(event.get("status"), Some(&serde_json::json!(502)));
        assert_eq!(event.get("result"), Some(&serde_json::json!("error")));
        assert_eq!(
            event.get("failureReason"),
            Some(&serde_json::json!("HTTP response stream failed"))
        );
        assert_eq!(event.get("failureStage"), Some(&serde_json::json!("read")));
        Ok(())
    }

    #[test]
    fn controlled_http_timing_records_terminal_at_stream_end() -> Result<(), Box<dyn Error>> {
        let metrics = Arc::new(Metrics::default());
        let control = Arc::new(HttpTimingControl::default());
        let mut timing = HttpTiming::new(HttpTimingInput {
            metrics: Arc::clone(&metrics),
            started_at: Instant::now(),
            path: "/v1/responses".to_owned(),
            status: StatusCode::OK.as_u16(),
            raw_bytes: 10,
            sent_bytes: 10,
            compressed: false,
            traffic: HttpTraffic::DIRECT,
            failure_reason: None,
            control: Some(Arc::clone(&control)),
        });
        control.complete();
        timing.finish_stream_end();

        let event = serde_json::to_value(
            metrics
                .traffic_snapshot()
                .recent_requests
                .into_iter()
                .next()
                .ok_or("controlled terminal event missing")?,
        )?;
        assert_eq!(event.get("status"), Some(&serde_json::json!(200)));
        assert_eq!(event.get("result"), Some(&serde_json::json!("success")));
        assert!(event.get("durationMs").is_some());
        Ok(())
    }

    #[test]
    fn direct_http_timing_records_incomplete_sse_as_error() -> Result<(), Box<dyn Error>> {
        let metrics = Arc::new(Metrics::default());
        let mut timing = HttpTiming::new(HttpTimingInput {
            metrics: Arc::clone(&metrics),
            started_at: Instant::now(),
            path: "/v1/responses".to_owned(),
            status: StatusCode::OK.as_u16(),
            raw_bytes: 10,
            sent_bytes: 10,
            compressed: false,
            traffic: HttpTraffic::DIRECT,
            failure_reason: None,
            control: None,
        });
        timing.observe(
            br#"data: {"type":"response.output_text.delta","delta":"hi"}

"#,
        );
        timing.finish_stream_end();

        let event = serde_json::to_value(
            metrics
                .traffic_snapshot()
                .recent_requests
                .into_iter()
                .next()
                .ok_or("direct incomplete stream event missing")?,
        )?;
        assert_eq!(event.get("status"), Some(&serde_json::json!(502)));
        assert_eq!(event.get("result"), Some(&serde_json::json!("error")));
        assert!(event.get("durationMs").is_some());
        Ok(())
    }

    #[test]
    fn direct_http_timing_records_empty_sse_as_error() -> Result<(), Box<dyn Error>> {
        let metrics = Arc::new(Metrics::default());
        let mut timing = HttpTiming::new(HttpTimingInput {
            metrics: Arc::clone(&metrics),
            started_at: Instant::now(),
            path: "/v1/responses".to_owned(),
            status: StatusCode::OK.as_u16(),
            raw_bytes: 0,
            sent_bytes: 0,
            compressed: false,
            traffic: HttpTraffic::DIRECT,
            failure_reason: None,
            control: None,
        });
        timing.finish_stream_end();

        let event = serde_json::to_value(
            metrics
                .traffic_snapshot()
                .recent_requests
                .into_iter()
                .next()
                .ok_or("empty stream event missing")?,
        )?;
        assert_eq!(event.get("status"), Some(&serde_json::json!(502)));
        assert_eq!(event.get("result"), Some(&serde_json::json!("error")));
        Ok(())
    }

    #[test]
    fn direct_http_timing_accepts_a_terminal_sse_event() -> Result<(), Box<dyn Error>> {
        let metrics = Arc::new(Metrics::default());
        let mut timing = HttpTiming::new(HttpTimingInput {
            metrics: Arc::clone(&metrics),
            started_at: Instant::now(),
            path: "/v1/responses".to_owned(),
            status: StatusCode::OK.as_u16(),
            raw_bytes: 10,
            sent_bytes: 10,
            compressed: false,
            traffic: HttpTraffic::DIRECT,
            failure_reason: None,
            control: None,
        });
        timing.observe(
            br#"data: {"type":"response.completed"}

"#,
        );
        timing.finish_stream_end();

        let event = serde_json::to_value(
            metrics
                .traffic_snapshot()
                .recent_requests
                .into_iter()
                .next()
                .ok_or("direct terminal stream event missing")?,
        )?;
        assert_eq!(event.get("status"), Some(&serde_json::json!(200)));
        assert_eq!(event.get("result"), Some(&serde_json::json!("success")));
        Ok(())
    }

    #[test]
    fn direct_http_timing_accepts_output_followed_by_terminal_sse_event()
    -> Result<(), Box<dyn Error>> {
        let metrics = Arc::new(Metrics::default());
        let mut timing = HttpTiming::new(HttpTimingInput {
            metrics: Arc::clone(&metrics),
            started_at: Instant::now(),
            path: "/v1/responses".to_owned(),
            status: StatusCode::OK.as_u16(),
            raw_bytes: 10,
            sent_bytes: 10,
            compressed: false,
            traffic: HttpTraffic::DIRECT,
            failure_reason: None,
            control: None,
        });
        timing.observe(
            br#"data: {"type":"response.output_text.delta","delta":"hi"}

data: {"type":"response.completed"}

"#,
        );
        timing.finish_stream_end();

        let event = serde_json::to_value(
            metrics
                .traffic_snapshot()
                .recent_requests
                .into_iter()
                .next()
                .ok_or("direct terminal stream event missing")?,
        )?;
        assert_eq!(event.get("status"), Some(&serde_json::json!(200)));
        assert_eq!(event.get("result"), Some(&serde_json::json!("success")));
        assert!(event.get("firstTokenMs").is_some());
        Ok(())
    }

    #[test]
    fn controlled_http_timing_records_cancellation_once() -> Result<(), Box<dyn Error>> {
        let metrics = Arc::new(Metrics::default());
        let control = Arc::new(HttpTimingControl::default());
        let mut timing = HttpTiming::new(HttpTimingInput {
            metrics: Arc::clone(&metrics),
            started_at: Instant::now(),
            path: "/v1/responses".to_owned(),
            status: StatusCode::OK.as_u16(),
            raw_bytes: 10,
            sent_bytes: 10,
            compressed: false,
            traffic: HttpTraffic::DIRECT,
            failure_reason: None,
            control: Some(Arc::clone(&control)),
        });
        control.cancel();
        timing.finish();
        timing.finish();

        let event = serde_json::to_value(
            metrics
                .traffic_snapshot()
                .recent_requests
                .into_iter()
                .next()
                .ok_or("cancellation event missing")?,
        )?;
        assert_eq!(event.get("status"), Some(&serde_json::json!(499)));
        assert_eq!(event.get("result"), Some(&serde_json::json!("error")));
        assert_eq!(
            event.get("failureReason"),
            Some(&serde_json::json!("request cancelled by client"))
        );
        assert!(event.get("durationMs").is_some());
        assert_eq!(metrics.traffic_snapshot().recent_requests.len(), 1);
        Ok(())
    }

    #[test]
    fn one_http_outcome_updates_atomic_event_and_persisted_route_once() -> Result<(), Box<dyn Error>>
    {
        // Given: one direct HTTP outcome and no route side-channel write.
        let root = tempfile::tempdir()?;
        let path = root.path().join("traffic.jsonl");
        let metrics = Metrics::default();

        // When: the existing Metrics seam records the completed outcome once.
        metrics.record_http(HttpRequestMetric {
            path: "/v1/responses",
            status: 201,
            raw_bytes: 100,
            sent_bytes: 50,
            compressed: true,
            result: traffic::TrafficResult::Success,
            route: traffic::TrafficRoute::DirectHttp,
            failure_reason: None,
        });
        metrics.save_traffic(&path)?;

        // Then: atomics, recent traffic, and persistence agree on one outcome.
        let live = metrics.snapshot();
        assert_eq!(live.requests, 1);
        assert_eq!(live.direct_http, 1);
        assert_eq!(metrics.traffic_snapshot().recent_requests.len(), 1);
        assert_eq!(Metrics::load_traffic(&path).snapshot().direct_http, 1);

        Ok(())
    }

    #[test]
    fn only_successful_responses_advance_activation_evidence() {
        let metrics = Metrics::default();

        metrics.record_http(HttpRequestMetric {
            path: "/v1/responses",
            status: 200,
            raw_bytes: 100,
            sent_bytes: 50,
            compressed: true,
            result: traffic::TrafficResult::Success,
            route: traffic::TrafficRoute::DirectHttp,
            failure_reason: None,
        });
        metrics.record_http(HttpRequestMetric {
            path: "/v1/responses",
            status: 502,
            raw_bytes: 100,
            sent_bytes: 50,
            compressed: false,
            result: traffic::TrafficResult::Success,
            route: traffic::TrafficRoute::DirectHttp,
            failure_reason: None,
        });
        metrics.record_http(HttpRequestMetric {
            path: "/v1/models",
            status: 200,
            raw_bytes: 100,
            sent_bytes: 50,
            compressed: false,
            result: traffic::TrafficResult::Success,
            route: traffic::TrafficRoute::DirectHttp,
            failure_reason: None,
        });
        metrics.record_http(HttpRequestMetric {
            path: "/v1/responses",
            status: 200,
            raw_bytes: 100,
            sent_bytes: 50,
            compressed: false,
            result: traffic::TrafficResult::Error,
            route: traffic::TrafficRoute::DirectHttp,
            failure_reason: None,
        });
        metrics.record_websocket_connected();
        metrics.record_websocket_outcome(
            traffic::TrafficRecord {
                timestamp_ms: traffic::now_ms(),
                status: 1011,
                path: "/v1/responses",
                raw_bytes: 100,
                sent_bytes: 50,
                transport: traffic::TrafficTransport::Ws,
                result: traffic::TrafficResult::Error,
                route: Some(traffic::TrafficRoute::HybridWs),
                failure_phase: Some(traffic::FailurePhase::HybridActive),
                failure_reason: Some("upstream failed after send"),
            },
            true,
        );

        assert_eq!(metrics.snapshot().successful_responses, 1);

        metrics.record_websocket_outcome(
            traffic::TrafficRecord {
                timestamp_ms: traffic::now_ms(),
                status: StatusCode::SWITCHING_PROTOCOLS.as_u16(),
                path: "/v1/responses",
                raw_bytes: 100,
                sent_bytes: 50,
                transport: traffic::TrafficTransport::Ws,
                result: traffic::TrafficResult::Success,
                route: Some(traffic::TrafficRoute::HybridWs),
                failure_phase: None,
                failure_reason: None,
            },
            true,
        );

        assert_eq!(metrics.snapshot().successful_responses, 2);
    }

    #[test]
    fn hybrid_http_413_records_active_failure_phase() -> Result<(), Box<dyn Error>> {
        for traffic in [HttpTraffic::HYBRID_COLD_START, HttpTraffic::HYBRID_RECOVERY] {
            let metrics = Metrics::default();
            metrics.record_http(HttpRequestMetric {
                path: "/v1/responses",
                status: 413,
                raw_bytes: 100,
                sent_bytes: 50,
                compressed: false,
                result: traffic.result,
                route: traffic.route,
                failure_reason: Some("HTTP upstream returned status 413"),
            });

            let event = metrics
                .traffic_snapshot()
                .recent_requests
                .into_iter()
                .next()
                .ok_or("Hybrid HTTP 413 traffic event missing")?;
            let event = serde_json::to_value(event)?;
            assert_eq!(event.get("result"), Some(&serde_json::json!("error")));
            assert_eq!(
                event.get("failurePhase"),
                Some(&serde_json::json!("hybridActive"))
            );
            assert_eq!(
                event.get("failureReason"),
                Some(&serde_json::json!("HTTP upstream returned status 413"))
            );
        }
        Ok(())
    }

    #[test]
    fn hybrid_http_success_outcomes_preserve_route_classification() -> Result<(), Box<dyn Error>> {
        for (traffic, cold_start, recovery, fallbacks) in [
            (HttpTraffic::HYBRID_COLD_START, 1, 0, 0),
            (HttpTraffic::HYBRID_RECOVERY, 0, 1, 1),
            (HttpTraffic::HYBRID_POLICY, 0, 0, 0),
        ] {
            // Given: one successful Hybrid HTTP outcome.
            let metrics = Metrics::default();

            // When: the final outcome crosses the Metrics seam once.
            metrics.record_http(HttpRequestMetric {
                path: "/v1/responses",
                status: 201,
                raw_bytes: 100,
                sent_bytes: 50,
                compressed: false,
                result: traffic.result,
                route: traffic.route,
                failure_reason: None,
            });

            // Then: its existing route and fallback classification remain intact.
            let snapshot = metrics.snapshot();
            assert_eq!(snapshot.requests, 1);
            assert_eq!(snapshot.hybrid_cold_start_http, cold_start);
            assert_eq!(snapshot.hybrid_recovery_http, recovery);
            assert_eq!(snapshot.http_fallbacks, fallbacks);
            let event = metrics
                .traffic_snapshot()
                .recent_requests
                .into_iter()
                .next()
                .ok_or("Hybrid HTTP traffic event missing")?;
            let event = serde_json::to_value(event)?;
            assert_eq!(
                event.get("result"),
                Some(&serde_json::to_value(traffic.result)?)
            );
            assert_eq!(
                event.get("route"),
                Some(&serde_json::to_value(traffic.route)?)
            );
        }
        Ok(())
    }

    #[test]
    fn one_hybrid_ws_active_failure_records_one_final_outcome() -> Result<(), Box<dyn Error>> {
        // Given: one sent Hybrid WS request that later fails while active.
        let root = tempfile::tempdir()?;
        let path = root.path().join("traffic.jsonl");
        let metrics = Metrics::default();

        // When: its final outcome crosses the Metrics seam once.
        metrics.record_websocket_outcome(
            traffic::TrafficRecord {
                timestamp_ms: traffic::now_ms(),
                status: 1011,
                path: "/v1/responses",
                raw_bytes: 100,
                sent_bytes: 50,
                transport: traffic::TrafficTransport::Ws,
                result: traffic::TrafficResult::Error,
                route: Some(traffic::TrafficRoute::HybridWs),
                failure_phase: Some(traffic::FailurePhase::HybridActive),
                failure_reason: Some("upstream failed after send"),
            },
            true,
        );
        metrics.save_traffic(&path)?;

        // Then: message, failure, event, and persisted route each advance once.
        let snapshot = metrics.snapshot();
        assert_eq!(snapshot.websocket_messages, 1);
        assert_eq!(snapshot.websocket_failures, 1);
        assert_eq!(snapshot.websocket_raw_bytes, 100);
        assert_eq!(snapshot.websocket_sent_bytes, 50);
        assert!(snapshot.websocket_zstd_verified);
        assert_eq!(snapshot.hybrid_ws, 1);
        let events = metrics.traffic_snapshot().recent_requests;
        assert_eq!(events.len(), 1);
        let event = serde_json::to_value(events.into_iter().next())?;
        assert_eq!(event.get("result"), Some(&serde_json::json!("error")));
        assert_eq!(
            event.get("failurePhase"),
            Some(&serde_json::json!("hybridActive"))
        );
        assert_eq!(Metrics::load_traffic(&path).snapshot().hybrid_ws, 1);
        Ok(())
    }

    async fn read_http_head(stream: &mut TcpStream) -> Result<Vec<u8>, std::io::Error> {
        let mut head = Vec::new();
        let mut byte = [0_u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
            stream.read_exact(&mut byte).await?;
            head.push(byte[0]);
        }
        Ok(head)
    }

    async fn accept_test_websocket(
        mut stream: TcpStream,
        subprotocol: Option<&str>,
    ) -> Option<(WebSocketStream<TcpStream>, String)> {
        let head = String::from_utf8(read_http_head(&mut stream).await.ok()?).ok()?;
        let key = http_header_value(&head, "Sec-WebSocket-Key")?;
        let accept = derive_accept_key(key.as_bytes());
        let protocol = subprotocol.map_or_else(String::new, |protocol| {
            format!("Sec-WebSocket-Protocol: {protocol}\r\n")
        });
        let response = format!(
            "HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Accept: {accept}\r\n{protocol}\r\n"
        );
        stream.write_all(response.as_bytes()).await.ok()?;
        let websocket = WebSocketStream::from_raw_socket(stream, Role::Server, None).await;
        Some((websocket, head))
    }

    fn http_header_value<'a>(head: &'a str, expected_name: &str) -> Option<&'a str> {
        head.lines().find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case(expected_name)
                .then(|| value.trim())
        })
    }

    async fn private_echo_upstream(
        listener: TcpListener,
        headers_tx: oneshot::Sender<String>,
        messages_tx: oneshot::Sender<CapturedPrivateMessages>,
    ) {
        let Ok((stream, _)) = listener.accept().await else {
            return;
        };
        let Some((mut websocket, head)) =
            accept_test_websocket(stream, Some(PRIVATE_WEBSOCKET_SUBPROTOCOL)).await
        else {
            return;
        };
        let _ = headers_tx.send(head);
        let Some(Ok(WebSocketMessage::Binary(text_envelope))) = websocket.next().await else {
            return;
        };
        let Ok(text) = decode_private_message(&text_envelope) else {
            return;
        };
        let Ok(text_response) =
            encode_private_message(b"response response response response", false)
        else {
            return;
        };
        if websocket
            .send(WebSocketMessage::Binary(Bytes::from(text_response)))
            .await
            .is_err()
        {
            return;
        }
        let Some(Ok(WebSocketMessage::Binary(binary_envelope))) = websocket.next().await else {
            return;
        };
        let Ok(binary) = decode_private_message(&binary_envelope) else {
            return;
        };
        let Ok(binary_response) = encode_private_message(&binary.payload, true) else {
            return;
        };
        if websocket
            .send(WebSocketMessage::Binary(Bytes::from(binary_response)))
            .await
            .is_err()
        {
            return;
        }
        let _ = messages_tx.send((
            (text.payload, text.original_binary, text.compressed),
            (binary.payload, binary.original_binary, binary.compressed),
        ));
        let _ = websocket.next().await;
    }

    async fn private_rejection_upstream(
        listener: TcpListener,
        private_headers_tx: oneshot::Sender<String>,
        fallback_headers_tx: oneshot::Sender<String>,
    ) {
        let mut private_headers_tx = Some(private_headers_tx);
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                return;
            };
            let Some((mut websocket, head)) = accept_test_websocket(stream, None).await else {
                return;
            };
            if http_header_value(&head, "Sec-WebSocket-Protocol")
                == Some(PRIVATE_WEBSOCKET_SUBPROTOCOL)
            {
                if let Some(sender) = private_headers_tx.take() {
                    let _ = sender.send(head);
                }
                let _ = websocket.next().await;
                continue;
            }
            let _ = fallback_headers_tx.send(head);
            if let Some(Ok(message)) = websocket.next().await {
                let _ = websocket.send(message).await;
            }
            return;
        }
    }

    async fn private_invalid_frame_upstream(listener: TcpListener) {
        let Ok((stream, _)) = listener.accept().await else {
            return;
        };
        let Some((mut websocket, _)) =
            accept_test_websocket(stream, Some(PRIVATE_WEBSOCKET_SUBPROTOCOL)).await
        else {
            return;
        };
        let _ = websocket
            .send(WebSocketMessage::Text("invalid private frame".into()))
            .await;
        let _ = websocket.next().await;
    }

    async fn private_fragment_upstream(
        listener: TcpListener,
        captured_tx: oneshot::Sender<Vec<u8>>,
    ) {
        let Ok((stream, _)) = listener.accept().await else {
            return;
        };
        let Some((mut websocket, _)) =
            accept_test_websocket(stream, Some(PRIVATE_WEBSOCKET_SUBPROTOCOL)).await
        else {
            return;
        };
        let Some(Ok(WebSocketMessage::Binary(envelope))) = websocket.next().await else {
            return;
        };
        let Ok(decoded) = decode_private_message(&envelope) else {
            return;
        };
        let _ = captured_tx.send(decoded.payload);
        let Ok(response) = encode_private_message(b"fragment", false) else {
            return;
        };
        let _ = websocket
            .send(WebSocketMessage::Binary(Bytes::from(response)))
            .await;
        let _ = websocket.next().await;
    }

    async fn private_control_upstream(
        listener: TcpListener,
        start_rx: oneshot::Receiver<()>,
        captured_tx: oneshot::Sender<Bytes>,
    ) {
        let Ok((stream, _)) = listener.accept().await else {
            return;
        };
        let Some((mut websocket, _)) =
            accept_test_websocket(stream, Some(PRIVATE_WEBSOCKET_SUBPROTOCOL)).await
        else {
            return;
        };
        let Some(Ok(WebSocketMessage::Binary(_))) = websocket.next().await else {
            return;
        };
        if start_rx.await.is_err() {
            return;
        }
        let ping = Bytes::from_static(b"upstream-ping");
        if websocket
            .send(WebSocketMessage::Ping(ping.clone()))
            .await
            .is_err()
        {
            return;
        }
        let Ok(Some(Ok(WebSocketMessage::Pong(payload)))) =
            tokio::time::timeout(Duration::from_secs(1), websocket.next()).await
        else {
            return;
        };
        let _ = captured_tx.send(payload);
        let _ = websocket.next().await;
    }

    async fn upstream(
        State(captured): State<CapturedRequest>,
        headers: HeaderMap,
        body: Bytes,
    ) -> Response<Body> {
        *captured.lock().await = Some((headers, body));
        Response::builder()
            .status(StatusCode::CREATED)
            .header("content-type", "text/event-stream")
            .body(Body::from("data: ok\n\n"))
            .unwrap_or_else(|_| Response::new(Body::empty()))
    }

    async fn capture_target(
        State(captured): State<CapturedTarget>,
        OriginalUri(uri): OriginalUri,
        headers: HeaderMap,
        body: Bytes,
    ) -> Response<Body> {
        *captured.lock().await = Some((uri.to_string(), headers, body));
        Response::builder()
            .status(StatusCode::CREATED)
            .body(Body::from("ok"))
            .unwrap_or_else(|_| Response::new(Body::empty()))
    }

    async fn streaming_upstream() -> Response<Body> {
        let stream = futures_util::stream::unfold(0_u8, |state| async move {
            match state {
                0 => Some((
                    Ok::<Bytes, Infallible>(Bytes::from_static(
                        br#"data: {"type":"response.output_text.delta","delta":"first"}

"#,
                    )),
                    1,
                )),
                1 => {
                    tokio::time::sleep(Duration::from_millis(200)).await;
                    Some((
                        Ok::<Bytes, Infallible>(Bytes::from_static(b"data: second\n\n")),
                        2,
                    ))
                }
                _ => None,
            }
        });
        let mut response = Response::new(Body::from_stream(stream));
        response.headers_mut().insert(
            "content-type",
            "text/event-stream"
                .parse()
                .unwrap_or_else(|_| axum::http::HeaderValue::from_static("text/plain")),
        );
        response
    }

    #[tokio::test]
    async fn responses_aliases_share_canonical_http_route_and_preserve_identity()
    -> Result<(), Box<dyn Error>> {
        // Given: the New API exposes only its canonical Responses route.
        let captured = CapturedTarget::default();
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let app = Router::new()
            .route("/v1/responses", post(capture_target))
            .with_state(Arc::clone(&captured));
        let upstream_task = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let metrics = Arc::new(Metrics::default());
        let proxy = start_proxy(ProxyOptions {
            upstream: Url::parse(&format!("http://{address}/v1"))?,
            compression_enabled: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            websocket_enabled: Arc::new(std::sync::atomic::AtomicBool::new(true)),
            ai_cove_private_websocket_zstd: true,
            metrics: Arc::clone(&metrics),
            listen_port: 0,
        })
        .await?;
        let mut local = Url::parse(proxy.endpoint())?;
        let body = r#"{"model":"alias-model","input":"hello"}"#;
        let client = reqwest::Client::new();

        for (path, query) in [
            ("/v1/responses", "trace=canonical"),
            ("/v1/codex/responses", "trace=codex-v1"),
            ("/codex/responses", "trace=codex-root"),
        ] {
            // When: a canonical request or an explicit Responses alias is posted.
            local.set_path(path);
            local.set_query(Some(query));
            let response = client
                .post(local.as_str())
                .header("authorization", "Bearer alias-test")
                .header("x-ai-cove-agent", "18")
                .header("content-type", "application/json")
                .body(body)
                .send()
                .await?;

            // Then: New API sees one canonical path with the original query, headers, and body.
            let status = response.status();
            let response_body = response.text().await?;
            assert_eq!(status, StatusCode::CREATED, "body={response_body}");
            let (target, headers, forwarded_body) = captured
                .lock()
                .await
                .take()
                .ok_or("canonical upstream request missing")?;
            assert_eq!(target, format!("/v1/responses?{query}"));
            assert_eq!(
                headers
                    .get("authorization")
                    .and_then(|value| value.to_str().ok()),
                Some("Bearer alias-test")
            );
            assert_eq!(
                headers.get("x-ai-cove-agent").and_then(|v| v.to_str().ok()),
                (path != "/v1/responses").then_some("0")
            );
            assert_eq!(forwarded_body, body.as_bytes());
        }
        assert_eq!(metrics.snapshot().successful_responses, 3);

        // When: an unallowlisted path is posted.
        local.set_path("/v1/codex/chat/completions");
        local.set_query(None);
        let response = client
            .post(local.as_str())
            .header("authorization", "Bearer alias-test")
            .header("content-type", "application/json")
            .body(body)
            .send()
            .await?;

        // Then: Turbo does not silently rewrite it into Responses.
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        assert!(captured.lock().await.is_none());

        proxy.stop().await;
        upstream_task.abort();
        Ok(())
    }

    #[tokio::test]
    async fn direct_http_gemini_history_is_normalized_before_upstream() -> Result<(), Box<dyn Error>>
    {
        // Given: a direct Responses request has assistant content before a pending Gemini output.
        let captured = CapturedRequest::default();
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let app = Router::new()
            .route("/v1/responses", post(upstream))
            .with_state(Arc::clone(&captured));
        let upstream_task = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let proxy = start_proxy(ProxyOptions {
            upstream: Url::parse(&format!("http://{address}/v1"))?,
            compression_enabled: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            websocket_enabled: Arc::new(std::sync::atomic::AtomicBool::new(true)),
            ai_cove_private_websocket_zstd: false,
            metrics: Arc::new(Metrics::default()),
            listen_port: 0,
        })
        .await?;
        let body = r#"{"model":"gemini-3.8-flash","input":[{"type":"function_call","call_id":"call-1"},{"type":"message","role":"assistant","content":"working"},{"type":"function_call_output","call_id":"call-1","output":"ok"}]}"#;

        // When: the public HTTP proxy forwards the request.
        let response = reqwest::Client::new()
            .post(format!("{}/responses", proxy.endpoint()))
            .header("content-type", "application/json")
            .body(body)
            .send()
            .await?;

        // Then: the actual upstream body resolves the function call before assistant content.
        assert_eq!(response.status(), StatusCode::CREATED);
        let (_, forwarded) = captured
            .lock()
            .await
            .take()
            .ok_or("upstream request missing")?;
        let value: serde_json::Value = serde_json::from_slice(&forwarded)?;
        let item_types = value
            .get("input")
            .and_then(serde_json::Value::as_array)
            .ok_or("normalized input missing")?
            .iter()
            .filter_map(|item| item.get("type").and_then(serde_json::Value::as_str))
            .collect::<Vec<_>>();
        assert_eq!(
            item_types,
            vec!["function_call", "function_call_output", "message"]
        );

        proxy.stop().await;
        upstream_task.abort();
        Ok(())
    }

    #[tokio::test]
    async fn direct_http_deepseek_history_drops_unpaired_function_call()
    -> Result<(), Box<dyn Error>> {
        let captured = CapturedRequest::default();
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let app = Router::new()
            .route("/v1/responses", post(upstream))
            .with_state(Arc::clone(&captured));
        let upstream_task = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let proxy = start_proxy(ProxyOptions {
            upstream: Url::parse(&format!("http://{address}/v1"))?,
            compression_enabled: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            websocket_enabled: Arc::new(std::sync::atomic::AtomicBool::new(true)),
            ai_cove_private_websocket_zstd: false,
            metrics: Arc::new(Metrics::default()),
            listen_port: 0,
        })
        .await?;
        let body = r#"{"model":"deepseek-v4.1-flash","input":[{"type":"message","role":"user","content":"hi"},{"type":"function_call","call_id":"call-1","name":"exec_command","arguments":"{}"}]}"#;

        let response = reqwest::Client::new()
            .post(format!("{}/responses", proxy.endpoint()))
            .header("content-type", "application/json")
            .body(body)
            .send()
            .await?;

        assert_eq!(response.status(), StatusCode::CREATED);
        let (_, forwarded) = captured
            .lock()
            .await
            .take()
            .ok_or("upstream request missing")?;
        let value: serde_json::Value = serde_json::from_slice(&forwarded)?;
        let item_types = value
            .get("input")
            .and_then(serde_json::Value::as_array)
            .ok_or("repaired input missing")?
            .iter()
            .filter_map(|item| item.get("type").and_then(serde_json::Value::as_str))
            .collect::<Vec<_>>();
        assert_eq!(item_types, vec!["message"]);

        proxy.stop().await;
        upstream_task.abort();
        Ok(())
    }

    #[tokio::test]
    async fn turbo_image_marker_count_and_wire_encoding_are_independent()
    -> Result<(), Box<dyn Error>> {
        use base64::Engine as _;
        let captured = CapturedRequest::default();
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let app = Router::new()
            .route("/v1/responses", post(upstream))
            .with_state(Arc::clone(&captured));
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let enabled = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let proxy = start_proxy(ProxyOptions {
            upstream: Url::parse(&format!("http://{addr}/v1"))?,
            compression_enabled: Arc::clone(&enabled),
            websocket_enabled: Arc::new(std::sync::atomic::AtomicBool::new(true)),
            ai_cove_private_websocket_zstd: true,
            metrics: Arc::default(),
            listen_port: 0,
        })
        .await?;
        // Neither a cold capability cache nor an expired one may bypass image compression.
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_pixel(256, 256, image::Rgb([41, 110, 86]))
            .write_to(&mut png, image::ImageFormat::Png)?;
        let data = format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(png.into_inner())
        );
        let image = serde_json::json!({"type":"input_image","image_url":data});
        let pictures=serde_json::json!({"model":"fixture","input":[{"role":"user","content":vec![image;20]}]}).to_string();
        let escaped_pictures = pictures.replace("data:", r"\u0064\u0061\u0074\u0061\u003a");
        let text = serde_json::json!({"model":"fixture","input":"word ".repeat(500)}).to_string();
        let client = reqwest::Client::new();
        for (body, active, marker, wire) in [
            (&pictures, true, Some("v1/changed/20"), true),
            (&escaped_pictures, true, Some("v1/changed/20"), true),
            (&pictures, false, None, false),
            (&text, true, None, true),
        ] {
            if body == &escaped_pictures {
                proxy.set_capability_for_test("fixture", CapabilityTransport::HttpOnly);
                proxy.current_capability_probe().cache.expire_for_test();
            }
            enabled.store(active, Ordering::Relaxed);
            let reply = client
                .post(format!("{}/responses", proxy.endpoint()))
                .header("content-type", "application/json")
                .header(crate::image_processing::HEADER, "v1/changed/99")
                .body(body.clone())
                .send()
                .await?;
            assert_eq!(reply.status(), StatusCode::CREATED);
            let _ = reply.bytes().await?;
            let (headers, data) = captured.lock().await.take().ok_or("not sent")?;
            assert_eq!(
                headers
                    .get(crate::image_processing::HEADER)
                    .and_then(|v| v.to_str().ok()),
                marker
            );
            assert_eq!(
                headers
                    .get("content-encoding")
                    .and_then(|v| v.to_str().ok()),
                wire.then_some("zstd")
            );
            if marker.is_some() {
                let decoded = zstd::decode_all(std::io::Cursor::new(data))?;
                let obj: serde_json::Value = serde_json::from_slice(&decoded)?;
                assert!(
                    obj["input"][0]["content"][0]["image_url"]
                        .as_str()
                        .is_some_and(|s| s.starts_with("data:image/webp;"))
                );
            } else if !active {
                assert_eq!(data.as_ref(), body.as_bytes());
            }
        }
        proxy.stop().await;
        server.abort();
        Ok(())
    }

    #[tokio::test]
    async fn public_http_entry_compresses_json_and_records_real_metrics()
    -> Result<(), Box<dyn Error>> {
        let captured = CapturedRequest::default();
        let upstream_listener = TcpListener::bind("127.0.0.1:0").await?;
        let upstream_address = upstream_listener.local_addr()?;
        let upstream_app = Router::new()
            .route("/v1/responses", post(upstream))
            .with_state(Arc::clone(&captured));
        let upstream_task = tokio::spawn(async move {
            let _ = axum::serve(upstream_listener, upstream_app).await;
        });

        let compression_enabled = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let metrics = Arc::new(Metrics::default());
        let proxy = start_proxy(ProxyOptions {
            upstream: Url::parse(&format!("http://{upstream_address}/v1"))?,
            compression_enabled,
            websocket_enabled: Arc::new(std::sync::atomic::AtomicBool::new(true)),
            ai_cove_private_websocket_zstd: true,
            metrics: Arc::clone(&metrics),
            listen_port: 0,
        })
        .await?;
        let input = serde_json::json!({
            "model": "gpt-5.6-luna",
            "input": "repeat ".repeat(3000)
        })
        .to_string();

        let response = reqwest::Client::new()
            .post(format!("{}/responses", proxy.endpoint()))
            .header("content-type", "application/json")
            .header("authorization", "Bearer test-only")
            .header("user-agent", "codex_cli_rs/1.0")
            .header("x-ai-cove-agent", "8")
            .body(input.clone())
            .send()
            .await?;

        assert_eq!(response.status(), StatusCode::CREATED);
        assert_eq!(response.text().await?, "data: ok\n\n");
        let (headers, compressed) = captured
            .lock()
            .await
            .take()
            .ok_or("upstream request missing")?;
        assert_eq!(
            headers
                .get("content-encoding")
                .and_then(|v| v.to_str().ok()),
            Some("zstd")
        );
        assert_eq!(
            headers.get("authorization").and_then(|v| v.to_str().ok()),
            Some("Bearer test-only")
        );
        assert_eq!(
            headers
                .get("x-ai-cove-client")
                .and_then(|v| v.to_str().ok()),
            Some("turbo")
        );
        assert_eq!(
            headers
                .get("x-ai-cove-client-version")
                .and_then(|v| v.to_str().ok()),
            Some(turbo_client_version())
        );
        assert_eq!(headers.get("x-ai-cove-agent").ok_or("agent")?, "0");
        let decoded = zstd::stream::decode_all(Cursor::new(compressed))?;
        assert_eq!(decoded, input.as_bytes());

        let snapshot = metrics.snapshot();
        assert_eq!(snapshot.requests, 1);
        assert_eq!(snapshot.direct_http, 1);
        assert_eq!(snapshot.hybrid_ws, 0);
        assert_eq!(snapshot.hybrid_cold_start_http, 0);
        assert_eq!(snapshot.hybrid_recovery_http, 0);
        assert_eq!(snapshot.raw_bytes, input.len() as u64);
        assert!(snapshot.sent_bytes < snapshot.raw_bytes);
        assert!(snapshot.compression_verified);
        let event = metrics
            .traffic_snapshot()
            .recent_requests
            .into_iter()
            .next()
            .ok_or("HTTP traffic event missing")?;
        let event = serde_json::to_value(event)?;
        assert_eq!(
            event.get("status").and_then(serde_json::Value::as_u64),
            Some(201)
        );
        assert_eq!(
            event.get("result").and_then(serde_json::Value::as_str),
            Some("success")
        );
        assert_eq!(
            event.get("route").and_then(serde_json::Value::as_str),
            Some("directHttp")
        );

        proxy.stop().await;
        upstream_task.abort();
        Ok(())
    }

    #[tokio::test]
    async fn failed_upstream_does_not_verify_compression() -> Result<(), Box<dyn Error>> {
        let unavailable = TcpListener::bind("127.0.0.1:0").await?;
        let upstream_address = unavailable.local_addr()?;
        drop(unavailable);
        let metrics = Arc::new(Metrics::default());
        let proxy = start_proxy(ProxyOptions {
            upstream: Url::parse(&format!("http://{upstream_address}/v1"))?,
            compression_enabled: Arc::new(std::sync::atomic::AtomicBool::new(true)),
            websocket_enabled: Arc::new(std::sync::atomic::AtomicBool::new(true)),
            ai_cove_private_websocket_zstd: false,
            metrics: Arc::clone(&metrics),
            listen_port: 0,
        })
        .await?;
        let input = serde_json::json!({ "input": "repeat ".repeat(2000) }).to_string();

        let response = reqwest::Client::new()
            .post(format!("{}/responses", proxy.endpoint()))
            .header("content-type", "application/json")
            .header("authorization", "Bearer secret-token")
            .header("cookie", "session=secret-cookie")
            .body(input.clone())
            .send()
            .await?;

        assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
        let snapshot = metrics.snapshot();
        assert_eq!(snapshot.requests, 1);
        assert!(!snapshot.compression_verified);
        let event = metrics
            .traffic_snapshot()
            .recent_requests
            .into_iter()
            .next()
            .ok_or("failed HTTP traffic event missing")?;
        let event = serde_json::to_value(event)?;
        assert_eq!(
            event.get("status").and_then(serde_json::Value::as_u64),
            Some(502)
        );
        assert_eq!(
            event.get("result").and_then(serde_json::Value::as_str),
            Some("error")
        );
        assert_eq!(
            event
                .get("failureReason")
                .and_then(serde_json::Value::as_str),
            Some("upstream request failed (stage=connect)")
        );
        assert_eq!(
            event
                .get("failureStage")
                .and_then(serde_json::Value::as_str),
            Some("connect")
        );
        let serialized = event.to_string();
        assert!(!serialized.contains("secret-token"));
        assert!(!serialized.contains("secret-cookie"));
        assert!(!serialized.contains(&input));
        assert_eq!(
            event.get("rawBytes").and_then(serde_json::Value::as_u64),
            Some(input.len() as u64)
        );
        let sent_bytes = event
            .get("sentBytes")
            .and_then(serde_json::Value::as_u64)
            .ok_or("failed HTTP sent bytes missing")?;
        assert!(sent_bytes > 0);
        assert!(sent_bytes < input.len() as u64);
        proxy.stop().await;
        Ok(())
    }

    #[test]
    fn private_zstd_v1_exact_vectors_round_trip() -> Result<(), Box<dyn Error>> {
        const TEXT_OK: &[u8] = b"AICZ\x01\x00\x00\x00\x00\x02ok";
        const BINARY_BYTES: &[u8] = b"AICZ\x01\x02\x00\x00\x00\x02\x00\xff";

        assert_eq!(PRIVATE_WEBSOCKET_SUBPROTOCOL, "ai-cove-zstd.v1");
        assert_eq!(encode_private_message(b"ok", false)?, TEXT_OK);
        assert_eq!(encode_private_message(&[0, 0xff], true)?, BINARY_BYTES);

        let text = decode_private_message(TEXT_OK)?;
        assert_eq!(text.payload, b"ok");
        assert!(!text.original_binary);
        assert!(!text.compressed);

        let binary = decode_private_message(BINARY_BYTES)?;
        assert_eq!(binary.payload, [0, 0xff]);
        assert!(binary.original_binary);
        assert!(!binary.compressed);
        Ok(())
    }

    #[test]
    fn private_zstd_v1_decodes_cross_language_vector() -> Result<(), Box<dyn Error>> {
        const ENVELOPE: &[u8] = b"AICZ\x01\x01\x00\x00\x25\x00\x28\xb5\x2f\xfd\x60\x00\x24\x7d\x01\x00\x54\x02\x7b\x22\x74\x79\x70\x65\x22\x3a\x22\x72\x65\x73\x70\x6f\x6e\x73\x65\x2e\x63\x72\x65\x61\x74\x65\x22\x2c\x22\x69\x6e\x70\x75\x74\x22\x3a\x5b\x5d\x7d\x01\x54\x16\x05\x31\xc5\x26\x28";
        let expected = br#"{"type":"response.create","input":[]}"#.repeat(256);

        let decoded = decode_private_message(ENVELOPE)?;

        assert_eq!(decoded.payload, expected);
        assert!(!decoded.original_binary);
        assert!(decoded.compressed);
        Ok(())
    }

    #[test]
    fn private_zstd_v1_compresses_only_when_smaller() -> Result<(), Box<dyn Error>> {
        let original = b"repeat repeat repeat repeat repeat repeat repeat repeat".repeat(512);

        let encoded = encode_private_message(&original, false)?;

        assert_eq!(encoded.get(..4), Some(b"AICZ".as_slice()));
        assert_eq!(encoded.get(4), Some(&1));
        assert_eq!(encoded.get(5), Some(&1));
        assert!(encoded.len() - PRIVATE_ENVELOPE_HEADER_BYTES < original.len());
        let decoded = decode_private_message(&encoded)?;
        assert_eq!(decoded.payload, original);
        assert!(decoded.compressed);
        Ok(())
    }

    #[test]
    fn private_zstd_v1_rejects_invalid_vectors_with_contract_close_codes() {
        let cases: [(&[u8], u16); 8] = [
            (b"AIC", 1002),
            (b"NOPE\x01\x00\x00\x00\x00\x00", 1002),
            (b"AICZ\x02\x00\x00\x00\x00\x00", 1002),
            (b"AICZ\x01\x04\x00\x00\x00\x00", 1002),
            (b"AICZ\x01\x00\x08\x00\x00\x01", 1009),
            (b"AICZ\x01\x00\x00\x00\x00\x01\xff", 1007),
            (b"AICZ\x01\x01\x00\x00\x00\x01\x00", 1002),
            (b"AICZ\x01\x01\x00\x00\x00\x64\x00", 1007),
        ];

        for (vector, expected_code) in cases {
            let error = decode_private_message(vector).expect_err("vector must fail");
            assert_eq!(error.close_code, expected_code);
        }
    }

    #[test]
    fn private_zstd_v1_reports_decoded_length_mismatch_as_invalid_data()
    -> Result<(), Box<dyn Error>> {
        let original = b"a".repeat(64);
        let compressed = zstd::stream::encode_all(Cursor::new(&original), 3)?;
        let declared_len = u32::try_from(original.len() + 1)?;
        let mut envelope = b"AICZ\x01\x01".to_vec();
        envelope.extend_from_slice(&declared_len.to_be_bytes());
        envelope.extend_from_slice(&compressed);

        let error = decode_private_message(&envelope).expect_err("length mismatch must fail");

        assert_eq!(error.close_code, 1007);
        Ok(())
    }

    #[test]
    fn private_zstd_v1_rejects_window_above_message_limit() {
        const OVERSIZED_WINDOW_FRAME: &[u8] =
            &[0x28, 0xb5, 0x2f, 0xfd, 0x00, 0x90, 0x23, 0x03, 0x00, b'x'];
        let mut envelope = b"AICZ\x01\x01\x00\x00\x00\x64".to_vec();
        envelope.extend_from_slice(OVERSIZED_WINDOW_FRAME);

        let error = decode_private_message(&envelope).expect_err("oversized window must fail");

        assert_eq!(error.close_code, 1007);
        assert_eq!(error.to_string(), "zstd payload is damaged");
    }

    #[tokio::test]
    async fn compression_off_keeps_body_and_filters_connection_headers()
    -> Result<(), Box<dyn Error>> {
        let captured = CapturedRequest::default();
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let app = Router::new()
            .route("/v1/responses", post(upstream))
            .with_state(Arc::clone(&captured));
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let proxy = start_proxy(ProxyOptions {
            upstream: Url::parse(&format!("http://{address}/v1"))?,
            compression_enabled: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            websocket_enabled: Arc::new(std::sync::atomic::AtomicBool::new(true)),
            ai_cove_private_websocket_zstd: false,
            metrics: Arc::new(Metrics::default()),
            listen_port: 0,
        })
        .await?;
        let input = r#"{"input":"plain"}"#;

        reqwest::Client::new()
            .post(format!("{}/responses", proxy.endpoint()))
            .header("content-type", "application/json")
            .header("connection", "x-remove")
            .header("x-remove", "secret-hop")
            .header("x-ai-cove-agent", "3")
            .header("originator", "codex_desktop")
            .body(input)
            .send()
            .await?;

        let (headers, body) = captured
            .lock()
            .await
            .take()
            .ok_or("upstream request missing")?;
        assert_eq!(body, input);
        assert!(!headers.contains_key("content-encoding"));
        assert!(!headers.contains_key("connection"));
        assert!(!headers.contains_key("x-remove"));
        assert!(!headers.contains_key("x-ai-cove-agent"));
        proxy.stop().await;
        task.abort();
        Ok(())
    }

    #[tokio::test]
    async fn failed_uploads_are_local_and_record_only_received_bytes() -> Result<(), Box<dyn Error>>
    {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let metrics = Arc::new(Metrics::default());
        let proxy = start_proxy(ProxyOptions {
            upstream: Url::parse(&format!("http://{}/v1", listener.local_addr()?))?,
            compression_enabled: Arc::new(AtomicBool::new(true)),
            websocket_enabled: Arc::new(AtomicBool::new(true)),
            ai_cove_private_websocket_zstd: false,
            metrics: Arc::clone(&metrics),
            listen_port: 0,
        })
        .await?;
        let port = Url::parse(proxy.endpoint())?.port().ok_or("missing port")?;
        for (body, status, code) in [
            (
                "Content-Length: 1000\r\n\r\n{}",
                499,
                "request_body_interrupted",
            ),
            (
                "Transfer-Encoding: chunked\r\n\r\n2\r\n{}\r\nZ\r\n",
                400,
                "request_body_read_failed",
            ),
        ] {
            let mut client = TcpStream::connect(("127.0.0.1", port)).await?;
            let request = format!(
                "POST /v1/responses HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n{body}"
            );
            client.write_all(request.as_bytes()).await?;
            client.shutdown().await?;
            let mut response = String::new();
            tokio::time::timeout(Duration::from_secs(3), client.read_to_string(&mut response))
                .await??;
            let events = metrics.traffic_snapshot().recent_requests;
            let event = serde_json::to_value(events.last().ok_or("missing request")?)?;
            assert_eq!(event.get("status"), Some(&serde_json::json!(status)));
            assert_eq!(
                event.get("failureStage"),
                Some(&serde_json::json!("localRequestBody"))
            );
            assert_eq!(event.get("rawBytes"), Some(&serde_json::json!(2)));
            assert_eq!(event.get("sentBytes"), Some(&serde_json::json!(0)));
            assert_eq!(event.get("result"), Some(&serde_json::json!("error")));
            assert!(response.contains(code));
        }
        assert!(
            tokio::time::timeout(Duration::from_millis(20), listener.accept())
                .await
                .is_err()
        );
        proxy.stop().await;
        Ok(())
    }

    #[tokio::test]
    async fn sse_first_chunk_is_forwarded_without_full_response_buffering()
    -> Result<(), Box<dyn Error>> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let app = Router::new().route("/v1/responses", post(streaming_upstream));
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        let metrics = Arc::new(Metrics::default());
        let proxy = start_proxy(ProxyOptions {
            upstream: Url::parse(&format!("http://{address}/v1"))?,
            compression_enabled: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            websocket_enabled: Arc::new(std::sync::atomic::AtomicBool::new(true)),
            ai_cove_private_websocket_zstd: false,
            metrics: Arc::clone(&metrics),
            listen_port: 0,
        })
        .await?;
        let response = reqwest::Client::new()
            .post(format!("{}/responses", proxy.endpoint()))
            .body("{}")
            .send()
            .await?;
        let mut stream = response.bytes_stream();
        let first = tokio::time::timeout(Duration::from_millis(100), stream.next())
            .await?
            .ok_or("missing first SSE chunk")??;
        assert_eq!(
            first,
            Bytes::from_static(
                br#"data: {"type":"response.output_text.delta","delta":"first"}

"#,
            )
        );
        while stream.next().await.transpose()?.is_some() {}
        let event = serde_json::to_value(
            metrics
                .traffic_snapshot()
                .recent_requests
                .into_iter()
                .next()
                .ok_or("timed streaming event missing")?,
        )?;
        assert!(
            event
                .get("firstTokenMs")
                .and_then(serde_json::Value::as_u64)
                .is_some()
        );
        assert!(
            event
                .get("durationMs")
                .and_then(serde_json::Value::as_u64)
                .is_some_and(|duration| duration >= 180)
        );

        proxy.stop().await;
        task.abort();
        Ok(())
    }

    #[tokio::test]
    async fn private_websocket_zstd_translates_messages_without_deflate()
    -> Result<(), Box<dyn Error>> {
        let upstream_listener = TcpListener::bind("127.0.0.1:0").await?;
        let upstream_address = upstream_listener.local_addr()?;
        let (headers_tx, headers_rx) = oneshot::channel();
        let (messages_tx, messages_rx) = oneshot::channel();
        let upstream_task = tokio::spawn(private_echo_upstream(
            upstream_listener,
            headers_tx,
            messages_tx,
        ));
        let metrics = Arc::new(Metrics::default());
        let proxy = start_proxy(ProxyOptions {
            upstream: Url::parse(&format!("http://{upstream_address}/v1"))?,
            compression_enabled: Arc::new(std::sync::atomic::AtomicBool::new(true)),
            websocket_enabled: Arc::new(std::sync::atomic::AtomicBool::new(true)),
            ai_cove_private_websocket_zstd: true,
            metrics: Arc::clone(&metrics),
            listen_port: 0,
        })
        .await?;
        let endpoint = Url::parse(proxy.endpoint())?;
        let mut request = format!(
            "ws://127.0.0.1:{}/v1/responses",
            endpoint.port().ok_or("missing port")?
        )
        .into_client_request()?;
        request.headers_mut().insert(
            header::SEC_WEBSOCKET_EXTENSIONS,
            header::HeaderValue::from_static("permessage-deflate"),
        );
        request.headers_mut().insert(
            header::AUTHORIZATION,
            header::HeaderValue::from_static("Bearer test-only"),
        );

        let (mut client, response) = connect_async(request).await?;
        assert!(
            !response
                .headers()
                .contains_key(header::SEC_WEBSOCKET_EXTENSIONS)
        );
        assert!(
            !response
                .headers()
                .contains_key(header::SEC_WEBSOCKET_PROTOCOL)
        );
        let text_input = "request ".repeat(4096);
        client
            .send(WebSocketMessage::Text(text_input.clone().into()))
            .await?;
        assert_eq!(
            client.next().await.ok_or("missing text response")??,
            WebSocketMessage::Text("response response response response".into())
        );
        client
            .send(WebSocketMessage::Binary(Bytes::from_static(&[0, 0xff])))
            .await?;
        assert_eq!(
            client.next().await.ok_or("missing binary response")??,
            WebSocketMessage::Binary(Bytes::from_static(&[0, 0xff]))
        );
        client.close(None).await?;

        let upstream_head = headers_rx.await?;
        assert_eq!(
            http_header_value(&upstream_head, "Sec-WebSocket-Extensions"),
            None
        );
        assert_eq!(
            http_header_value(&upstream_head, "Sec-WebSocket-Protocol"),
            Some(PRIVATE_WEBSOCKET_SUBPROTOCOL)
        );
        assert_eq!(
            http_header_value(&upstream_head, "Authorization"),
            Some("Bearer test-only")
        );
        assert_eq!(
            http_header_value(&upstream_head, "X-AI-Cove-Client"),
            Some("turbo")
        );
        assert_eq!(
            http_header_value(&upstream_head, "X-AI-Cove-Client-Version"),
            Some(turbo_client_version())
        );
        let (text, binary) = messages_rx.await?;
        assert_eq!(text.0, text_input.as_bytes());
        assert!(!text.1);
        assert!(text.2);
        assert_eq!(binary.0, [0, 0xff]);
        assert!(binary.1);
        assert!(!binary.2);
        let snapshot = metrics.snapshot();
        assert!(snapshot.websocket_zstd_verified);
        assert_eq!(snapshot.websocket_messages, 2);
        assert!(snapshot.websocket_sent_bytes < snapshot.websocket_raw_bytes);
        assert_eq!(snapshot.websocket_failures, 0);

        proxy.stop().await;
        upstream_task.abort();
        Ok(())
    }

    #[tokio::test]
    async fn private_subprotocol_rejection_reconnects_transparently_with_deflate()
    -> Result<(), Box<dyn Error>> {
        let upstream_listener = TcpListener::bind("127.0.0.1:0").await?;
        let upstream_address = upstream_listener.local_addr()?;
        let (private_headers_tx, private_headers_rx) = oneshot::channel();
        let (fallback_headers_tx, fallback_headers_rx) = oneshot::channel();
        let upstream_task = tokio::spawn(private_rejection_upstream(
            upstream_listener,
            private_headers_tx,
            fallback_headers_tx,
        ));
        let metrics = Arc::new(Metrics::default());
        let proxy = start_proxy(ProxyOptions {
            upstream: Url::parse(&format!("http://{upstream_address}/v1"))?,
            compression_enabled: Arc::new(std::sync::atomic::AtomicBool::new(true)),
            websocket_enabled: Arc::new(std::sync::atomic::AtomicBool::new(true)),
            ai_cove_private_websocket_zstd: true,
            metrics: Arc::clone(&metrics),
            listen_port: 0,
        })
        .await?;
        let endpoint = Url::parse(proxy.endpoint())?;
        let mut request = format!(
            "ws://127.0.0.1:{}/v1/responses",
            endpoint.port().ok_or("missing port")?
        )
        .into_client_request()?;
        request.headers_mut().insert(
            header::SEC_WEBSOCKET_EXTENSIONS,
            header::HeaderValue::from_static("permessage-deflate"),
        );
        request.headers_mut().insert(
            header::CONNECTION,
            header::HeaderValue::from_static("Upgrade, x-hop, x-ai-cove-agent"),
        );
        request.headers_mut().insert(
            "originator",
            header::HeaderValue::from_static("codex_desktop"),
        );
        request
            .headers_mut()
            .insert("x-ai-cove-agent", header::HeaderValue::from_static("13"));
        request.headers_mut().insert(
            header::HeaderName::from_static("x-hop"),
            header::HeaderValue::from_static("secret-hop"),
        );
        request.headers_mut().insert(
            header::HeaderName::from_static("keep-alive"),
            header::HeaderValue::from_static("timeout=5"),
        );
        request
            .headers_mut()
            .insert(header::TE, header::HeaderValue::from_static("trailers"));
        let (mut client, _) = connect_async(request).await?;
        client
            .send(WebSocketMessage::Text("fallback".into()))
            .await?;
        assert_eq!(
            client.next().await.ok_or("missing fallback echo")??,
            WebSocketMessage::Text("fallback".into())
        );
        client.close(None).await?;

        let private_headers = private_headers_rx.await?;
        assert_eq!(
            http_header_value(&private_headers, "Sec-WebSocket-Extensions"),
            None
        );
        assert_eq!(
            http_header_value(&private_headers, "Sec-WebSocket-Protocol"),
            Some(PRIVATE_WEBSOCKET_SUBPROTOCOL)
        );
        assert_eq!(
            http_header_value(&private_headers, "Connection"),
            Some("Upgrade")
        );
        assert_eq!(
            http_header_value(&private_headers, "Upgrade"),
            Some("websocket")
        );
        assert_eq!(http_header_value(&private_headers, "x-hop"), None);
        assert_eq!(http_header_value(&private_headers, "keep-alive"), None);
        assert_eq!(http_header_value(&private_headers, "TE"), None);
        let fallback_headers = fallback_headers_rx.await?;
        assert_eq!(
            http_header_value(&private_headers, "X-AI-Cove-Agent"),
            Some("0")
        );
        assert_eq!(
            http_header_value(&fallback_headers, "X-AI-Cove-Agent"),
            Some("0")
        );
        assert_eq!(
            http_header_value(&fallback_headers, "Sec-WebSocket-Extensions"),
            Some("permessage-deflate")
        );
        assert_eq!(
            http_header_value(&fallback_headers, "Sec-WebSocket-Protocol"),
            None
        );
        assert_eq!(
            http_header_value(&fallback_headers, "Connection"),
            Some("upgrade")
        );
        assert_eq!(
            http_header_value(&fallback_headers, "Upgrade"),
            Some("websocket")
        );
        assert_eq!(http_header_value(&fallback_headers, "x-hop"), None);
        assert_eq!(http_header_value(&fallback_headers, "keep-alive"), None);
        assert_eq!(http_header_value(&fallback_headers, "TE"), None);
        assert!(!metrics.snapshot().websocket_zstd_verified);

        proxy.stop().await;
        upstream_task.abort();
        Ok(())
    }

    #[tokio::test]
    async fn accepted_private_protocol_rejects_text_data_frame_with_1002()
    -> Result<(), Box<dyn Error>> {
        let upstream_listener = TcpListener::bind("127.0.0.1:0").await?;
        let upstream_address = upstream_listener.local_addr()?;
        let upstream_task = tokio::spawn(private_invalid_frame_upstream(upstream_listener));
        let metrics = Arc::new(Metrics::default());
        let proxy = start_proxy(ProxyOptions {
            upstream: Url::parse(&format!("http://{upstream_address}/v1"))?,
            compression_enabled: Arc::new(std::sync::atomic::AtomicBool::new(true)),
            websocket_enabled: Arc::new(std::sync::atomic::AtomicBool::new(true)),
            ai_cove_private_websocket_zstd: true,
            metrics: Arc::clone(&metrics),
            listen_port: 0,
        })
        .await?;
        let endpoint = Url::parse(proxy.endpoint())?;
        let request = format!(
            "ws://127.0.0.1:{}/v1/responses",
            endpoint.port().ok_or("missing port")?
        )
        .into_client_request()?;
        let (mut client, _) = connect_async(request).await?;
        client.send(WebSocketMessage::Text("legacy".into())).await?;

        let close = client.next().await.ok_or("missing protocol close")??;
        let WebSocketMessage::Close(Some(frame)) = close else {
            return Err("expected close frame".into());
        };
        assert_eq!(frame.code, CloseCode::Protocol);
        let snapshot = metrics.snapshot();
        assert!(!snapshot.websocket_zstd_verified);
        assert_eq!(snapshot.websocket_failures, 1);
        let event = metrics
            .traffic_snapshot()
            .recent_requests
            .into_iter()
            .last()
            .ok_or("private protocol error traffic event missing")?;
        let event = serde_json::to_value(event)?;
        assert_eq!(
            event.get("status").and_then(serde_json::Value::as_u64),
            Some(1002)
        );
        assert_eq!(
            event.get("result").and_then(serde_json::Value::as_str),
            Some("error")
        );

        proxy.stop().await;
        upstream_task.abort();
        Ok(())
    }

    #[tokio::test]
    async fn private_websocket_reassembles_fragmented_text_before_zstd()
    -> Result<(), Box<dyn Error>> {
        let upstream_listener = TcpListener::bind("127.0.0.1:0").await?;
        let upstream_address = upstream_listener.local_addr()?;
        let (captured_tx, captured_rx) = oneshot::channel();
        let upstream_task = tokio::spawn(private_fragment_upstream(upstream_listener, captured_tx));
        let proxy = start_proxy(ProxyOptions {
            upstream: Url::parse(&format!("http://{upstream_address}/v1"))?,
            compression_enabled: Arc::new(std::sync::atomic::AtomicBool::new(true)),
            websocket_enabled: Arc::new(std::sync::atomic::AtomicBool::new(true)),
            ai_cove_private_websocket_zstd: true,
            metrics: Arc::new(Metrics::default()),
            listen_port: 0,
        })
        .await?;
        let endpoint = Url::parse(proxy.endpoint())?;
        let request = format!(
            "ws://127.0.0.1:{}/v1/responses",
            endpoint.port().ok_or("missing port")?
        )
        .into_client_request()?;
        let (mut client, _) = connect_async(request).await?;

        client
            .send(WebSocketMessage::Frame(Frame::message(
                Bytes::from_static(b"frag"),
                OpCode::Data(Data::Text),
                false,
            )))
            .await?;
        client
            .send(WebSocketMessage::Frame(Frame::message(
                Bytes::from_static(b"ment"),
                OpCode::Data(Data::Continue),
                true,
            )))
            .await?;
        assert_eq!(
            client.next().await.ok_or("missing fragment response")??,
            WebSocketMessage::Text("fragment".into())
        );
        assert_eq!(captured_rx.await?, b"fragment");
        client.close(None).await?;

        proxy.stop().await;
        upstream_task.abort();
        Ok(())
    }

    #[tokio::test]
    async fn private_websocket_keeps_ping_pong_as_control_frames() -> Result<(), Box<dyn Error>> {
        let upstream_listener = TcpListener::bind("127.0.0.1:0").await?;
        let upstream_address = upstream_listener.local_addr()?;
        let (start_tx, start_rx) = oneshot::channel();
        let (captured_tx, captured_rx) = oneshot::channel();
        let upstream_task = tokio::spawn(private_control_upstream(
            upstream_listener,
            start_rx,
            captured_tx,
        ));
        let proxy = start_proxy(ProxyOptions {
            upstream: Url::parse(&format!("http://{upstream_address}/v1"))?,
            compression_enabled: Arc::new(std::sync::atomic::AtomicBool::new(true)),
            websocket_enabled: Arc::new(std::sync::atomic::AtomicBool::new(true)),
            ai_cove_private_websocket_zstd: true,
            metrics: Arc::new(Metrics::default()),
            listen_port: 0,
        })
        .await?;
        let endpoint = Url::parse(proxy.endpoint())?;
        let request = format!(
            "ws://127.0.0.1:{}/v1/responses",
            endpoint.port().ok_or("missing port")?
        )
        .into_client_request()?;
        let (mut client, _) = connect_async(request).await?;
        let probe = Bytes::from_static(b"client-ping");

        client.send(WebSocketMessage::Ping(probe.clone())).await?;
        let reply = tokio::time::timeout(Duration::from_secs(1), client.next())
            .await?
            .ok_or("missing pong")??;
        assert_eq!(reply, WebSocketMessage::Pong(probe));
        client.send(WebSocketMessage::Text("legacy".into())).await?;
        start_tx.send(()).map_err(|()| "upstream start failed")?;
        assert_eq!(captured_rx.await?, Bytes::from_static(b"upstream-ping"));
        let unexpected = tokio::time::timeout(Duration::from_millis(250), client.next()).await;
        assert!(
            unexpected.is_err(),
            "control frames must not cross websocket legs: {unexpected:?}"
        );
        client.close(None).await?;

        proxy.stop().await;
        upstream_task.abort();
        Ok(())
    }

    #[tokio::test]
    async fn websocket_upgrade_preserves_extensions_bytes_and_close() -> Result<(), Box<dyn Error>>
    {
        let upstream_listener = TcpListener::bind("127.0.0.1:0").await?;
        let upstream_address = upstream_listener.local_addr()?;
        let (captured_tx, captured_rx) = oneshot::channel();
        let upstream_task = tokio::spawn(async move {
            let Ok((mut stream, _)) = upstream_listener.accept().await else {
                return;
            };
            let Ok(head) = read_http_head(&mut stream).await else {
                return;
            };
            let _ = captured_tx.send(String::from_utf8_lossy(&head).into_owned());
            let response = b"HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Accept: test-only\r\nSec-WebSocket-Extensions: permessage-deflate\r\n\r\n";
            if stream.write_all(response).await.is_err() {
                return;
            }
            let mut payload = [0_u8; 4];
            if stream.read_exact(&mut payload).await.is_ok() {
                let _ = stream.write_all(&payload).await;
            }
        });
        let metrics = Arc::new(Metrics::default());
        let proxy = start_proxy(ProxyOptions {
            upstream: Url::parse(&format!("http://{upstream_address}/v1"))?,
            compression_enabled: Arc::new(std::sync::atomic::AtomicBool::new(true)),
            websocket_enabled: Arc::new(std::sync::atomic::AtomicBool::new(true)),
            ai_cove_private_websocket_zstd: false,
            metrics: Arc::clone(&metrics),
            listen_port: 0,
        })
        .await?;
        let endpoint = Url::parse(proxy.endpoint())?;
        let mut client =
            TcpStream::connect(("127.0.0.1", endpoint.port().ok_or("missing port")?)).await?;
        client
            .write_all(
                b"GET /v1/codex/responses HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: keep-alive, Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Key: test-only\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Extensions: permessage-deflate\r\nAuthorization: Bearer test-only\r\n\r\n",
            )
            .await?;

        let response = String::from_utf8(read_http_head(&mut client).await?)?;
        assert!(response.starts_with("HTTP/1.1 101"));
        assert!(
            response
                .to_ascii_lowercase()
                .contains("sec-websocket-extensions: permessage-deflate")
        );
        let payload = [0x82, 0x02, b'o', b'k'];
        client.write_all(&payload).await?;
        client.shutdown().await?;
        let mut echoed = [0_u8; 4];
        client.read_exact(&mut echoed).await?;
        assert_eq!(echoed, payload);
        assert_eq!(client.read(&mut [0_u8; 1]).await?, 0);

        let upstream_head = captured_rx.await?;
        assert!(upstream_head.starts_with("GET /v1/responses HTTP/1.1"));
        assert!(
            upstream_head
                .to_ascii_lowercase()
                .contains("sec-websocket-extensions: permessage-deflate")
        );
        assert!(
            upstream_head
                .to_ascii_lowercase()
                .contains("authorization: bearer test-only")
        );
        let snapshot = metrics.snapshot();
        assert!(snapshot.websocket_verified);
        assert_eq!(snapshot.websocket_handshakes, 1);
        assert_eq!(snapshot.http_fallbacks, 0);
        tokio::time::timeout(Duration::from_secs(1), metrics.traffic_recorded.notified()).await?;
        let event = metrics
            .traffic_snapshot()
            .recent_requests
            .into_iter()
            .next()
            .ok_or("standard websocket traffic event missing")?;
        let event = serde_json::to_value(event)?;
        assert_eq!(
            event.get("status").and_then(serde_json::Value::as_u64),
            Some(101)
        );
        assert_eq!(
            event.get("rawBytes").and_then(serde_json::Value::as_u64),
            Some(4)
        );
        assert_eq!(
            event.get("sentBytes").and_then(serde_json::Value::as_u64),
            Some(4)
        );

        proxy.stop().await;
        upstream_task.abort();
        Ok(())
    }

    #[tokio::test]
    async fn websocket_failure_does_not_mark_unrelated_http_as_fallback()
    -> Result<(), Box<dyn Error>> {
        let captured = CapturedRequest::default();
        let upstream_listener = TcpListener::bind("127.0.0.1:0").await?;
        let upstream_address = upstream_listener.local_addr()?;
        let upstream_app = Router::new()
            .route("/v1/responses", post(upstream))
            .with_state(Arc::clone(&captured));
        let upstream_task = tokio::spawn(async move {
            let _ = axum::serve(upstream_listener, upstream_app).await;
        });
        let metrics = Arc::new(Metrics::default());
        let proxy = start_proxy(ProxyOptions {
            upstream: Url::parse(&format!("http://{upstream_address}/v1"))?,
            compression_enabled: Arc::new(std::sync::atomic::AtomicBool::new(true)),
            websocket_enabled: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            ai_cove_private_websocket_zstd: false,
            metrics: Arc::clone(&metrics),
            listen_port: 0,
        })
        .await?;
        let endpoint = Url::parse(proxy.endpoint())?;
        let mut client =
            TcpStream::connect(("127.0.0.1", endpoint.port().ok_or("missing port")?)).await?;
        client
            .write_all(
                b"GET /v1/responses HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Key: test-only\r\nSec-WebSocket-Version: 13\r\n\r\n",
            )
            .await?;
        let response = String::from_utf8(read_http_head(&mut client).await?)?;
        assert!(response.starts_with("HTTP/1.1 503"));

        let input = serde_json::json!({ "input": "repeat ".repeat(2000) }).to_string();
        let fallback = reqwest::Client::new()
            .post(format!("{}/responses", proxy.endpoint()))
            .header("content-type", "application/json")
            .body(input)
            .send()
            .await?;
        assert_eq!(fallback.status(), StatusCode::CREATED);
        let (headers, _) = captured.lock().await.take().ok_or("missing fallback")?;
        assert_eq!(
            headers
                .get("content-encoding")
                .and_then(|value| value.to_str().ok()),
            Some("zstd")
        );
        let snapshot = metrics.snapshot();
        assert_eq!(snapshot.http_fallbacks, 0);
        assert!(snapshot.compression_verified);
        assert_eq!(snapshot.websocket_handshakes, 0);

        proxy.stop().await;
        upstream_task.abort();
        Ok(())
    }

    #[tokio::test]
    async fn capability_refresh_populates_status_before_first_response_request()
    -> Result<(), Box<dyn Error>> {
        let upstream_listener = TcpListener::bind("127.0.0.1:0").await?;
        let upstream_address = upstream_listener.local_addr()?;
        let upstream_app = Router::new().route(
            "/v1/transport/capabilities",
            get(|| async {
                let mut response = Response::new(Body::from(
                    serde_json::json!({
                        "success": true,
                        "version": 1,
                        "object": "transport_capabilities",
                        "data": [{
                            "model": "probe-model",
                            "allowed": true,
                            "http": true,
                            "responses_websocket": false,
                            "reason_code": "no_responses_websocket_channel"
                        }]
                    })
                    .to_string(),
                ));
                response.headers_mut().insert(
                    axum::http::header::CONTENT_TYPE,
                    axum::http::HeaderValue::from_static("application/json"),
                );
                response
            }),
        );
        let upstream_task = tokio::spawn(async move {
            let _ = axum::serve(upstream_listener, upstream_app).await;
        });
        let directory = tempfile::tempdir()?;
        let proxy = start_proxy_with_policy(
            ProxyOptions {
                upstream: Url::parse(&format!("http://{upstream_address}/v1"))?,
                compression_enabled: Arc::new(std::sync::atomic::AtomicBool::new(true)),
                websocket_enabled: Arc::new(std::sync::atomic::AtomicBool::new(false)),
                ai_cove_private_websocket_zstd: true,
                metrics: Arc::new(Metrics::default()),
                listen_port: 0,
            },
            ModelPolicyStore::automatic(directory.path().join("policy.json")),
            None,
        )
        .await?;

        proxy.refresh_capabilities(&["probe-model".to_owned()]);
        for _ in 0..20 {
            if proxy.capability_statuses().contains_key("probe-model") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(
            proxy
                .capability_statuses()
                .get("probe-model")
                .map(|status| status.transport.as_str()),
            Some("http")
        );

        proxy.stop().await;
        upstream_task.abort();
        Ok(())
    }

    #[tokio::test]
    #[ignore = "requires AI_COVE_API_KEY and the live AI Cove endpoint"]
    async fn live_ai_cove_websocket_handshake_passes_through_turbo() -> Result<(), Box<dyn Error>> {
        let api_key = std::env::var("AI_COVE_API_KEY")?;
        let metrics = Arc::new(Metrics::default());
        let proxy = start_proxy(ProxyOptions {
            upstream: Url::parse("https://api.ai-cove.com/v1")?,
            compression_enabled: Arc::new(std::sync::atomic::AtomicBool::new(true)),
            websocket_enabled: Arc::new(std::sync::atomic::AtomicBool::new(true)),
            ai_cove_private_websocket_zstd: true,
            metrics: Arc::clone(&metrics),
            listen_port: 0,
        })
        .await?;
        let endpoint = Url::parse(proxy.endpoint())?;
        let mut client =
            TcpStream::connect(("127.0.0.1", endpoint.port().ok_or("missing port")?)).await?;
        let request = format!(
            "GET /v1/responses HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Extensions: permessage-deflate\r\nAuthorization: Bearer {api_key}\r\n\r\n"
        );
        client.write_all(request.as_bytes()).await?;

        let response = String::from_utf8(read_http_head(&mut client).await?)?;
        assert!(response.starts_with("HTTP/1.1 101"));
        client.shutdown().await?;
        for _ in 0..20 {
            if metrics.snapshot().websocket_handshakes == 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let snapshot = metrics.snapshot();
        assert!(snapshot.websocket_verified);
        assert_eq!(snapshot.websocket_handshakes, 1);

        proxy.stop().await;
        Ok(())
    }

    #[tokio::test]
    #[ignore = "requires codex, AI_COVE_API_KEY, and the live AI Cove endpoint"]
    async fn live_codex_request_uses_turbo_websocket() -> Result<(), Box<dyn Error>> {
        let api_key = std::env::var("AI_COVE_API_KEY")?;
        let metrics = Arc::new(Metrics::default());
        let proxy = start_proxy(ProxyOptions {
            upstream: Url::parse("https://api.ai-cove.com/v1")?,
            compression_enabled: Arc::new(std::sync::atomic::AtomicBool::new(true)),
            websocket_enabled: Arc::new(std::sync::atomic::AtomicBool::new(true)),
            ai_cove_private_websocket_zstd: true,
            metrics: Arc::clone(&metrics),
            listen_port: 0,
        })
        .await?;
        let codex_home = tempfile::tempdir()?;
        std::fs::write(
            codex_home.path().join("config.toml"),
            format!(
                r#"model = "gpt-5.6-luna"
model_provider = "turbo-test"
approval_policy = "never"
sandbox_mode = "read-only"

[model_providers.turbo-test]
name = "Turbo production test"
base_url = "{}"
env_key = "AI_COVE_API_KEY"
wire_api = "responses"
requires_openai_auth = false
supports_websockets = true
"#,
                proxy.endpoint()
            ),
        )?;
        let mut child = Command::new("codex")
            .args([
                "exec",
                "--skip-git-repo-check",
                "--ephemeral",
                "--sandbox",
                "read-only",
                "请执行一次只读 shell 工具 pwd，读取工具结果后只回复 OK，不要再调用工具。",
            ])
            .env("CODEX_HOME", codex_home.path())
            .env("AI_COVE_API_KEY", api_key)
            .current_dir(codex_home.path())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        let mut exit_status = None;
        for _ in 0..900 {
            if let Some(status) = child.try_wait()? {
                exit_status = Some(status);
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        if exit_status.is_none() {
            child.kill()?;
        }
        assert!(exit_status.is_some_and(|status| status.success()));
        for _ in 0..50 {
            if metrics.snapshot().websocket_active == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let snapshot = metrics.snapshot();
        let reconnects = snapshot.websocket_handshakes.saturating_sub(1);
        let messages_per_connection =
            (snapshot.websocket_handshakes == 1).then_some(snapshot.websocket_messages);
        eprintln!(
            "real Codex WebSocket lifecycle evidence: handshakes={}, messages={}, messages_per_connection={messages_per_connection:?}, reconnects={}, failures={}",
            snapshot.websocket_handshakes,
            snapshot.websocket_messages,
            reconnects,
            snapshot.websocket_failures,
        );
        assert!(snapshot.websocket_handshakes > 0);
        assert!(snapshot.websocket_messages > 0);
        if let Some(messages_per_connection) = messages_per_connection {
            assert!(
                messages_per_connection >= 2,
                "real Codex session did not produce a multi-message connection: handshakes={}, messages={}, reconnects={reconnects}",
                snapshot.websocket_handshakes,
                snapshot.websocket_messages,
            );
        }
        assert!(snapshot.websocket_zstd_verified);
        assert!(snapshot.websocket_sent_bytes < snapshot.websocket_raw_bytes);

        proxy.stop().await;
        Ok(())
    }
}
