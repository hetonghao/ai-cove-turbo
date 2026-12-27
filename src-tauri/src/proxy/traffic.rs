use std::{
    collections::{BTreeMap, VecDeque},
    fs::{self, File, OpenOptions},
    io::{self, BufRead, BufReader, Write},
    path::Path,
    sync::{Mutex, MutexGuard},
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use tempfile::NamedTempFile;
use tokio::sync::Notify;

use super::network_diagnostics::FailureStage;
use crate::routing::Agent;

mod window;

const BASE_BUCKET_MS: u64 = 10_000;
const RETENTION_MS: u64 = 25 * 60 * 60 * 1_000;
const RECENT_REQUEST_LIMIT: usize = 100;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "UPPERCASE")]
pub(crate) enum TrafficTransport {
    Http,
    Ws,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum TrafficResult {
    Success,
    Fallback,
    Error,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum TrafficRoute {
    HybridWs,
    HybridColdStartHttp,
    HybridRecoveryHttp,
    HybridPolicyHttp,
    HybridCapabilityHttp,
    HybridLargeRequestHttp,
    DirectHttp,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct TrafficRouteCounts {
    pub(crate) hybrid_ws: u64,
    pub(crate) hybrid_cold_start_http: u64,
    pub(crate) hybrid_recovery_http: u64,
    pub(crate) hybrid_policy_http: u64,
    pub(crate) hybrid_capability_http: u64,
    pub(crate) hybrid_large_request_http: u64,
    pub(crate) direct_http: u64,
}

impl TrafficRouteCounts {
    const fn record(&mut self, route: TrafficRoute) {
        let counter = match route {
            TrafficRoute::HybridWs => &mut self.hybrid_ws,
            TrafficRoute::HybridColdStartHttp => &mut self.hybrid_cold_start_http,
            TrafficRoute::HybridRecoveryHttp => &mut self.hybrid_recovery_http,
            TrafficRoute::HybridPolicyHttp => &mut self.hybrid_policy_http,
            TrafficRoute::HybridCapabilityHttp => &mut self.hybrid_capability_http,
            TrafficRoute::HybridLargeRequestHttp => &mut self.hybrid_large_request_http,
            TrafficRoute::DirectHttp => &mut self.direct_http,
        };
        *counter = counter.saturating_add(1);
    }

    const fn reset_displayed(&mut self) {
        self.hybrid_ws = 0;
        self.hybrid_cold_start_http = 0;
        self.hybrid_recovery_http = 0;
        self.hybrid_policy_http = 0;
        self.hybrid_capability_http = 0;
        self.direct_http = 0;
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum FailurePhase {
    HybridIdle,
    HybridActive,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RequestOrigin {
    agent: String,
    target_id: String,
    upstream_id: String,
    version: String,
    pub(super) api_format: crate::routing::ApiFormat,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RequestEvent {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    origin: Option<RequestOrigin>,
    // A client hint can label legacy requests, but cannot verify a binding.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    agent: Option<Agent>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    compressed: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    image_compression: Option<crate::image_processing::Report>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    platform_request_id: Option<String>,
    pub(crate) id: u64,
    timestamp_ms: u64,
    status: u16,
    path: String,
    raw_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    body_bytes: Option<usize>,
    sent_bytes: u64,
    transport: TrafficTransport,
    result: TrafficResult,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    route: Option<TrafficRoute>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    failure_phase: Option<FailurePhase>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    failure_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    failure_stage: Option<FailureStage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    first_frame_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    first_token_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    duration_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reasoning_effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    thread_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    connection_id: Option<String>,
    #[serde(skip)]
    pub(crate) temporary_name: Option<String>,
}

impl RequestEvent {
    pub(crate) fn thread_id(&self) -> Option<&str> {
        self.thread_id.as_deref()
    }

    pub(crate) fn is_successful_responses_for(
        &self,
        model: Option<&str>,
        binding: Option<&crate::routing::Binding>,
    ) -> bool {
        if model.is_some() && self.model.as_deref() != model {
            return false;
        }
        let current = match (&self.origin, binding) {
            (Some(origin), Some(binding)) => {
                origin.agent == Agent::Codex.id()
                    && origin.target_id == binding.target_id
                    && origin.version == binding.version
                    && origin.api_format == crate::routing::ApiFormat::OpenAiResponses
            }
            (None, None) => self.agent.is_none_or(|agent| agent == Agent::Codex),
            _ => false,
        };
        let completed = ((200..300).contains(&self.status) && self.result != TrafficResult::Error)
            || (self.status == 101
                && self.transport == TrafficTransport::Ws
                && self.route == Some(TrafficRoute::HybridWs)
                && self.result == TrafficResult::Success);
        current && completed && super::is_responses_path(&self.path)
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct RequestMetadata {
    pub(crate) origin: Option<RequestOrigin>,
    pub(super) agent: Option<Agent>,
    pub(super) compressed: Option<bool>,
    pub(crate) failure_stage: Option<FailureStage>,
    pub(crate) body_bytes: Option<usize>,
    pub(crate) image_compression: Option<crate::image_processing::Report>,
    pub(crate) platform_request_id: Option<String>,
    pub(crate) model: Option<String>,
    pub(crate) reasoning_effort: Option<String>,
    pub(crate) thread_id: Option<String>,
    pub(crate) session_id: Option<String>,
    pub(crate) connection_id: Option<String>,
    pub(crate) temporary_name: Option<String>,
}

impl RequestMetadata {
    pub(super) fn assign(&mut self, binding: &crate::routing::Binding, path: &str) {
        // Native clients can choose a model dynamically or use it on several endpoints.
        // The resolved route identifies the client and the actual protocol used.
        self.agent = Some(binding.agent);
        self.origin = super::bindings::path_format(path).map(|(api_format, _)| RequestOrigin {
            agent: binding.agent.id().into(),
            target_id: binding.target_id.clone(),
            upstream_id: binding.source.id.clone(),
            version: binding.version.clone(),
            api_format,
        });
        self.temporary_name = None;
        self.thread_id = None;
        self.session_id = None;
        self.reasoning_effort = self.reasoning_effort.take().filter(|v| {
            matches!(
                v.as_str(),
                "low" | "high" | "medium" | "xhigh" | "none" | "minimal" | "max"
            )
        });
    }
}

// Hints select a local override on the shared endpoint. A binding always wins.
pub(super) fn header_agent(headers: &axum::http::HeaderMap) -> Option<Agent> {
    if headers.contains_key("x-codex-installation-id") || headers.contains_key("x-codex-window-id")
    {
        return Some(Agent::Codex);
    }
    ["originator", "user-agent"].into_iter().find_map(|name| {
        let product = headers
            .get(name)?
            .to_str()
            .ok()?
            .split('/')
            .next()?
            .trim()
            .to_ascii_lowercase();
        match product.as_str() {
            "codex_cli_rs"
            | "codex_desktop"
            | "codex_exec"
            | "codex_app_server"
            | "codex desktop"
            | "codex cli"
            | "codex_chatgpt_desktop"
            | "codex-tui"
            | "codex_vscode"
            | "codex_vscode_copilot"
            | "codex_app"
            | "codex_atlas"
            | "codex_sdk_ts" => Some(Agent::Codex),
            "claude-cli" | "claude-code" => Some(Agent::Claude),
            "pi-coding-agent" => Some(Agent::Pi),
            "minimax-code" => Some(Agent::Mcode),
            "deepseek-harness" => Some(Agent::Dsh),
            "antigravity" => Some(Agent::Agy),
            "kimi-cli" => Some(Agent::Kimi),
            "gemini-cli" => Some(Agent::Gemini),
            "github-copilot-cli" => Some(Agent::Copilot),
            "hermes-agent" => Some(Agent::Hermes),
            "oh-my-pi" => Some(Agent::Omp),
            _ => Agent::ALL.into_iter().find(|agent| agent.id() == product),
        }
    })
}

pub(super) fn path_agent(path: &str) -> Option<Agent> {
    matches!(path, "/codex/responses" | "/v1/codex/responses").then_some(Agent::Codex)
}

pub(crate) fn request_metadata(headers: &axum::http::HeaderMap, payload: &[u8]) -> RequestMetadata {
    let value = serde_json::from_slice::<serde_json::Value>(payload).ok();
    let object = value.as_ref().and_then(serde_json::Value::as_object);
    let client_metadata = object
        .and_then(|object| object.get("client_metadata"))
        .and_then(serde_json::Value::as_object);
    let header_turn_metadata = header_string(headers, "x-codex-turn-metadata")
        .and_then(|metadata| serde_json::from_str::<serde_json::Value>(&metadata).ok());
    let turn_metadata = client_metadata
        .and_then(|metadata| metadata.get("x-codex-turn-metadata"))
        .and_then(serde_json::Value::as_str)
        .and_then(|metadata| serde_json::from_str::<serde_json::Value>(metadata).ok())
        .or(header_turn_metadata);
    let header_thread_id = header_string(headers, "thread-id");
    let header_session_id = header_string(headers, "session-id");

    RequestMetadata {
        agent: turn_metadata
            .as_ref()
            .is_some_and(serde_json::Value::is_object)
            .then_some(Agent::Codex)
            .or_else(|| header_agent(headers)),
        reasoning_effort: value
            .as_ref()
            .and_then(|body| {
                body.pointer("/reasoning/effort")
                    .or_else(|| body.get("reasoning_effort"))
            })
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|effort| !effort.is_empty())
            .map(str::to_owned),
        model: object
            .and_then(|object| object.get("model"))
            .and_then(serde_json::Value::as_str)
            .filter(|value| !value.trim().is_empty())
            .map(str::to_owned),
        thread_id: turn_metadata
            .as_ref()
            .and_then(|metadata| metadata.get("thread_id"))
            .and_then(serde_json::Value::as_str)
            .or_else(|| {
                client_metadata
                    .and_then(|metadata| metadata.get("thread_id"))
                    .and_then(serde_json::Value::as_str)
            })
            .or(header_thread_id.as_deref())
            .filter(|value| !value.trim().is_empty())
            .map(str::to_owned),
        session_id: turn_metadata
            .as_ref()
            .and_then(|metadata| metadata.get("session_id"))
            .and_then(serde_json::Value::as_str)
            .or_else(|| {
                client_metadata
                    .and_then(|metadata| metadata.get("session_id"))
                    .and_then(serde_json::Value::as_str)
            })
            .or(header_session_id.as_deref())
            .filter(|value| !value.trim().is_empty())
            .map(str::to_owned),
        temporary_name: (payload.len() <= 1_048_576)
            .then(|| {
                value
                    .as_ref()
                    .and_then(super::session_name_hint::from_value)
            })
            .flatten(),
        ..RequestMetadata::default()
    }
}

fn header_string(headers: &axum::http::HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct TrafficRecord<'a> {
    pub(crate) timestamp_ms: u64,
    pub(crate) status: u16,
    pub(crate) path: &'a str,
    pub(crate) raw_bytes: u64,
    pub(crate) sent_bytes: u64,
    pub(crate) transport: TrafficTransport,
    pub(crate) result: TrafficResult,
    pub(crate) route: Option<TrafficRoute>,
    pub(crate) failure_phase: Option<FailurePhase>,
    pub(crate) failure_reason: Option<&'a str>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TrafficTotals {
    requests: u64,
    raw_bytes: u64,
    sent_bytes: u64,
}

impl TrafficTotals {
    const fn add_record(&mut self, record: TrafficRecord<'_>) {
        self.requests += 1;
        self.raw_bytes = self.raw_bytes.saturating_add(record.raw_bytes);
        self.sent_bytes = self.sent_bytes.saturating_add(record.sent_bytes);
    }

    const fn add_totals(&mut self, totals: Self) {
        self.requests = self.requests.saturating_add(totals.requests);
        self.raw_bytes = self.raw_bytes.saturating_add(totals.raw_bytes);
        self.sent_bytes = self.sent_bytes.saturating_add(totals.sent_bytes);
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TrafficSeries {
    #[serde(skip_serializing_if = "Option::is_none")]
    agent: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    upstream_id: Option<String>,
    transport: TrafficTransport,
    result: TrafficResult,
    requests: u64,
    raw_bytes: u64,
    sent_bytes: u64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TrafficBucket {
    pub(crate) start_ms: u64,
    pub(crate) end_ms: u64,
    series: Vec<TrafficSeries>,
}

impl TrafficBucket {
    #[cfg(test)]
    fn requests(&self) -> u64 {
        self.series.iter().map(|series| series.requests).sum()
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TrafficWindow {
    pub(crate) minutes: u16,
    bucket_seconds: u16,
    current_period_start_ms: u64,
    pub(crate) buckets: Vec<TrafficBucket>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
struct BaseBucket {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    by_source: BTreeMap<String, [TrafficTotals; 6]>,
    start_ms: u64,
    totals: [TrafficTotals; 6],
}

#[derive(Debug, Default)]
struct TrafficState {
    latest_timestamp_ms: u64,
    next_id: u64,
    recent_requests: VecDeque<RequestEvent>,
    buckets: VecDeque<BaseBucket>,
    route_counts: TrafficRouteCounts,
    dirty_from_ms: Option<u64>,
    window_cache: Option<WindowCache>,
}

#[derive(Debug)]
struct WindowCache {
    period_start_ms: u64,
    windows: Vec<TrafficWindow>,
}

#[derive(Clone, Debug)]
pub(crate) struct TrafficSnapshot {
    pub(crate) recent_requests: Vec<RequestEvent>,
    pub(crate) windows: Vec<TrafficWindow>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct TrafficDelta {
    latest_timestamp_ms: u64,
    next_id: u64,
    recent_requests: Vec<RequestEvent>,
    buckets: Vec<BaseBucket>,
    #[serde(default)]
    route_counts: TrafficRouteCounts,
}

#[derive(Debug, Default)]
pub(crate) struct TrafficStore {
    state: Mutex<TrafficState>,
    write: Mutex<()>,
    changed: Notify,
}

impl TrafficStore {
    pub(crate) fn load(path: &Path) -> Self {
        Self::load_at(path, now_ms())
    }

    fn load_at(path: &Path, now_ms: u64) -> Self {
        let mut state = TrafficState::default();
        if let Ok(file) = File::open(path) {
            let cutoff = now_ms.saturating_sub(RETENTION_MS);
            let mut reader = BufReader::new(file);
            let mut line = Vec::new();
            while let Ok(1..) = reader.read_until(b'\n', &mut line) {
                if let Ok(mut delta) = serde_json::from_slice::<TrafficDelta>(&line) {
                    delta
                        .buckets
                        .retain(|bucket| bucket.start_ms.saturating_add(BASE_BUCKET_MS) > cutoff);
                    state.apply(delta);
                }
                line.clear();
            }
        }
        state.trim(now_ms);
        Self {
            state: Mutex::new(state),
            ..Self::default()
        }
    }

    pub(crate) async fn wait_for_changes(&self) {
        while lock(&self.state).dirty_from_ms.is_none() {
            self.changed.notified().await;
        }
    }

    fn mark_dirty(&self, state: &mut TrafficState, bucket_start_ms: u64) {
        let was_clean = state.dirty_from_ms.is_none();
        state.dirty_from_ms = Some(
            state
                .dirty_from_ms
                .map_or(bucket_start_ms, |current| current.min(bucket_start_ms)),
        );
        if was_clean {
            self.changed.notify_one();
        }
    }

    pub(crate) fn save(&self, path: &Path) -> io::Result<()> {
        let _write = lock(&self.write);
        let (dirty_from_ms, delta) = {
            let mut state = lock(&self.state);
            let Some(dirty_from_ms) = state.dirty_from_ms.take() else {
                return Ok(());
            };
            (dirty_from_ms, state.delta_from(dirty_from_ms))
        };
        let result = (|| {
            let parent = path
                .parent()
                .ok_or_else(|| io::Error::other("traffic path has no parent"))?;
            fs::create_dir_all(parent)?;
            let mut file = OpenOptions::new().create(true).append(true).open(path)?;
            file.write_all(b"\n")?;
            serde_json::to_writer(&mut file, &delta).map_err(io::Error::other)?;
            file.write_all(b"\n")?;
            file.sync_all()?;
            Ok(())
        })();
        if result.is_err() {
            self.mark_dirty(&mut lock(&self.state), dirty_from_ms);
        }
        result
    }

    pub(crate) fn compact(&self, path: &Path) -> io::Result<()> {
        self.compact_at(path, now_ms())
    }

    fn compact_at(&self, path: &Path, now_ms: u64) -> io::Result<()> {
        let _write = lock(&self.write);
        let (pending_from_ms, delta) = {
            let mut state = lock(&self.state);
            state.trim(now_ms);
            let pending_from_ms = state.dirty_from_ms.take();
            (pending_from_ms, state.delta_from(0))
        };
        let result = (|| {
            let parent = path
                .parent()
                .ok_or_else(|| io::Error::other("traffic path has no parent"))?;
            fs::create_dir_all(parent)?;
            let mut temporary = NamedTempFile::new_in(parent)?;
            serde_json::to_writer(&mut temporary, &delta).map_err(io::Error::other)?;
            temporary.write_all(b"\n")?;
            temporary.as_file().sync_all()?;
            temporary.persist(path).map_err(|error| error.error)?;
            Ok(())
        })();
        if let (Err(_), Some(dirty_from_ms)) = (&result, pending_from_ms) {
            self.mark_dirty(&mut lock(&self.state), dirty_from_ms);
        }
        result
    }

    pub(crate) fn record(&self, record: TrafficRecord<'_>) {
        self.record_with_timing(record, None, None);
    }

    pub(crate) fn record_with_timing(
        &self,
        record: TrafficRecord<'_>,
        first_token_ms: Option<u64>,
        duration_ms: Option<u64>,
    ) {
        self.record_with_timing_and_metadata(record, first_token_ms, duration_ms, None);
    }

    pub(crate) fn record_with_timing_and_metadata(
        &self,
        record: TrafficRecord<'_>,
        first_token_ms: Option<u64>,
        duration_ms: Option<u64>,
        metadata: Option<RequestMetadata>,
    ) {
        self.record_with_first_frame_timing_and_metadata(
            record,
            None,
            first_token_ms,
            duration_ms,
            metadata,
        );
    }

    pub(crate) fn record_with_first_frame_timing_and_metadata(
        &self,
        record: TrafficRecord<'_>,
        first_frame_ms: Option<u64>,
        first_token_ms: Option<u64>,
        duration_ms: Option<u64>,
        metadata: Option<RequestMetadata>,
    ) {
        if record.failure_phase == Some(FailurePhase::HybridIdle) && record.status != 1012 {
            return;
        }
        let origin = metadata.as_ref().and_then(|m| m.origin.clone());
        let managed = origin.is_some();
        let agent = metadata.as_ref().filter(|_| !managed).and_then(|m| m.agent);
        let group = origin
            .as_ref()
            .map(|o| format!("{}/{}", o.agent, o.upstream_id))
            .or_else(|| agent.map(|client| client.id().to_owned()));
        let failure_stage = metadata.as_ref().and_then(|m| m.failure_stage).or_else(|| {
            super::network_diagnostics::failure_stage_from_reason(record.failure_reason)
        });
        let event = RequestEvent {
            origin,
            agent,
            compressed: metadata.as_ref().and_then(|m| m.compressed),
            image_compression: metadata.as_ref().and_then(|m| m.image_compression.clone()),
            platform_request_id: if managed {
                None
            } else {
                metadata
                    .as_ref()
                    .and_then(|m| m.platform_request_id.clone())
            },
            id: 0,
            timestamp_ms: record.timestamp_ms,
            status: record.status,
            path: record.path.to_owned(),
            raw_bytes: record.raw_bytes,
            body_bytes: metadata.as_ref().and_then(|item| item.body_bytes),
            sent_bytes: record.sent_bytes,
            transport: record.transport,
            result: record.result,
            route: record.route,
            failure_phase: record.failure_phase,
            failure_reason: record.failure_reason.map(|reason| {
                if managed
                    && !matches!(
                        failure_stage,
                        Some(FailureStage::LocalRequestBody | FailureStage::ClientClosed)
                    )
                {
                    format!("上游请求失败（{}）", record.status)
                } else {
                    reason.to_owned()
                }
            }),
            failure_stage,
            first_frame_ms,
            first_token_ms,
            duration_ms,
            model: metadata.as_ref().and_then(|item| item.model.clone()),
            reasoning_effort: metadata
                .as_ref()
                .and_then(|item| item.reasoning_effort.clone()),
            thread_id: metadata
                .as_ref()
                .filter(|_| !managed)
                .and_then(|item| item.thread_id.clone()),
            session_id: metadata
                .as_ref()
                .filter(|_| !managed)
                .and_then(|item| item.session_id.clone()),
            connection_id: metadata
                .as_ref()
                .and_then(|item| item.connection_id.clone()),
            temporary_name: metadata
                .as_ref()
                .and_then(|item| item.temporary_name.clone()),
        };
        let mut state = lock(&self.state);
        state.next_id = state.next_id.saturating_add(1);
        let id = state.next_id;
        state
            .recent_requests
            .push_back(RequestEvent { id, ..event });
        if state.recent_requests.len() > RECENT_REQUEST_LIMIT {
            state.recent_requests.pop_front();
        }

        let bucket_start = align(record.timestamp_ms, BASE_BUCKET_MS);
        let index = match state
            .buckets
            .back()
            .map(|bucket| bucket.start_ms.cmp(&bucket_start))
        {
            None | Some(std::cmp::Ordering::Less) => {
                state.buckets.push_back(BaseBucket {
                    start_ms: bucket_start,
                    ..BaseBucket::default()
                });
                state.buckets.len().saturating_sub(1)
            }
            Some(std::cmp::Ordering::Equal) => state.buckets.len().saturating_sub(1),
            Some(std::cmp::Ordering::Greater) => {
                let index = state
                    .buckets
                    .iter()
                    .position(|bucket| bucket.start_ms >= bucket_start)
                    .unwrap_or(state.buckets.len());
                if state
                    .buckets
                    .get(index)
                    .is_none_or(|bucket| bucket.start_ms != bucket_start)
                {
                    state.buckets.insert(
                        index,
                        BaseBucket {
                            start_ms: bucket_start,
                            ..BaseBucket::default()
                        },
                    );
                }
                index
            }
        };
        if record.failure_phase != Some(FailurePhase::HybridIdle) {
            if let Some(route) = record.route {
                state.route_counts.record(route);
            }
            if let Some(totals) = state.buckets.get_mut(index).and_then(|bucket| {
                let totals = match group {
                    Some(key) => bucket.by_source.entry(key).or_default(),
                    None => &mut bucket.totals,
                };
                totals.get_mut(class_index(record.transport, record.result))
            }) {
                totals.add_record(record);
            }
        }

        state.latest_timestamp_ms = state.latest_timestamp_ms.max(record.timestamp_ms);
        let latest_timestamp_ms = state.latest_timestamp_ms;
        self.mark_dirty(&mut state, bucket_start);
        state.window_cache = None;
        state.trim(latest_timestamp_ms);
    }

    pub(crate) fn route_counts(&self) -> TrafficRouteCounts {
        lock(&self.state).route_counts
    }

    pub(crate) fn reset_displayed_route_counts(&self) {
        let mut state = lock(&self.state);
        state.route_counts.reset_displayed();
        self.mark_dirty(&mut state, 0);
    }

    pub(crate) fn snapshot(&self) -> TrafficSnapshot {
        self.snapshot_at(now_ms())
    }

    fn snapshot_at(&self, now_ms: u64) -> TrafficSnapshot {
        let mut state = lock(&self.state);
        let period_start_ms = align(now_ms, BASE_BUCKET_MS);
        let windows = match &state.window_cache {
            Some(cache) if cache.period_start_ms == period_start_ms => cache.windows.clone(),
            Some(_) | None => {
                let windows = window::build_windows(&state.buckets, now_ms);
                state.window_cache = Some(WindowCache {
                    period_start_ms,
                    windows: windows.clone(),
                });
                windows
            }
        };
        TrafficSnapshot {
            recent_requests: state.recent_requests.iter().cloned().collect(),
            windows,
        }
    }
}

impl TrafficState {
    fn apply(&mut self, delta: TrafficDelta) {
        self.latest_timestamp_ms = self.latest_timestamp_ms.max(delta.latest_timestamp_ms);
        self.next_id = self.next_id.max(delta.next_id);
        self.recent_requests = delta.recent_requests.into();
        self.route_counts = delta.route_counts;
        for bucket in delta.buckets {
            let index = self
                .buckets
                .iter()
                .position(|current| current.start_ms >= bucket.start_ms)
                .unwrap_or(self.buckets.len());
            if let Some(current) = self
                .buckets
                .get_mut(index)
                .filter(|current| current.start_ms == bucket.start_ms)
            {
                *current = bucket;
            } else {
                self.buckets.insert(index, bucket);
            }
        }
    }

    fn delta_from(&self, start_ms: u64) -> TrafficDelta {
        TrafficDelta {
            latest_timestamp_ms: self.latest_timestamp_ms,
            next_id: self.next_id,
            recent_requests: self.recent_requests.iter().cloned().collect(),
            route_counts: self.route_counts,
            buckets: self
                .buckets
                .iter()
                .filter(|bucket| bucket.start_ms >= start_ms)
                .cloned()
                .collect(),
        }
    }

    fn trim(&mut self, now_ms: u64) {
        self.window_cache = None;
        let cutoff = now_ms.saturating_sub(RETENTION_MS);
        self.recent_requests
            .retain(|request| request.timestamp_ms >= cutoff);
        while self.recent_requests.len() > RECENT_REQUEST_LIMIT {
            self.recent_requests.pop_front();
        }
        while self
            .buckets
            .front()
            .is_some_and(|bucket| bucket.start_ms + BASE_BUCKET_MS <= cutoff)
        {
            self.buckets.pop_front();
        }
    }
}

pub(crate) fn now_ms() -> u64 {
    u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis(),
    )
    .unwrap_or(u64::MAX)
}

const fn align(timestamp_ms: u64, bucket_ms: u64) -> u64 {
    timestamp_ms - timestamp_ms % bucket_ms
}

const fn class_index(transport: TrafficTransport, result: TrafficResult) -> usize {
    match (transport, result) {
        (TrafficTransport::Http, TrafficResult::Success) => 0,
        (TrafficTransport::Http, TrafficResult::Fallback) => 1,
        (TrafficTransport::Http, TrafficResult::Error) => 2,
        (TrafficTransport::Ws, TrafficResult::Success) => 3,
        (TrafficTransport::Ws, TrafficResult::Fallback) => 4,
        (TrafficTransport::Ws, TrafficResult::Error) => 5,
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(test)]
mod tests;
