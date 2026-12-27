use std::{
    mem,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU8, Ordering},
    },
    time::Instant,
};

use axum::body::Bytes;
use futures_util::{Stream, StreamExt};

use super::{
    HttpRequestMetric, HttpTraffic, Metrics, is_first_output_event_type, network_diagnostics,
};

const REQUEST_CANCELLED_STATUS: u16 = 499;
// Only the diagnostic copy is bounded. The original bytes are always streamed to the client.
const MAX_OBSERVED_FRAME_BYTES: usize = 4 * 1024 * 1024;

#[derive(Default)]
pub(super) struct HttpTimingControl {
    cancelled: AtomicBool,
    stream_failure: AtomicU8,
    completed: AtomicBool,
    recorded: AtomicBool,
}

impl HttpTimingControl {
    pub(super) fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
    }

    pub(super) fn fail_stream(&self) {
        self.stream_failure.store(1, Ordering::Release);
    }

    pub(super) fn fail_stream_error(&self) {
        self.stream_failure.store(2, Ordering::Release);
    }

    pub(super) fn complete(&self) {
        self.completed.store(true, Ordering::Release);
    }

    fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    fn stream_failure(&self) -> u8 {
        self.stream_failure.load(Ordering::Acquire)
    }

    fn is_completed(&self) -> bool {
        self.completed.load(Ordering::Acquire)
    }

    pub(super) fn claim_recording(&self) -> bool {
        self.recorded
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }
}

pub(super) struct HttpTimingInput {
    pub(super) metrics: Arc<Metrics>,
    pub(super) started_at: Instant,
    pub(super) path: String,
    pub(super) status: u16,
    pub(super) raw_bytes: u64,
    pub(super) sent_bytes: u64,
    pub(super) compressed: bool,
    pub(super) traffic: HttpTraffic,
    pub(super) failure_reason: Option<String>,
    pub(super) control: Option<Arc<HttpTimingControl>>,
}

pub(super) struct HttpTiming {
    input: HttpTimingInput,
    pending: Vec<u8>,
    data: Vec<u8>,
    first_frame_at: Option<Instant>,
    first_token_at: Option<Instant>,
    terminal_seen: bool,
    managed_failed: bool,
    json_response: bool,
    binding: Option<Arc<crate::routing::Binding>>,
    response_id: Option<String>,
    recorded: bool,
    metadata: Option<super::traffic::RequestMetadata>,
}

impl HttpTiming {
    pub(super) const fn new(input: HttpTimingInput) -> Self {
        Self {
            input,
            pending: Vec::new(),
            data: Vec::new(),
            first_frame_at: None,
            first_token_at: None,
            terminal_seen: false,
            managed_failed: false,
            json_response: false,
            binding: None,
            response_id: None,
            recorded: false,
            metadata: None,
        }
    }

    pub(super) fn set_metadata(&mut self, metadata: super::traffic::RequestMetadata) {
        self.metadata = Some(metadata);
    }

    pub(super) fn set_binding(&mut self, binding: Option<Arc<crate::routing::Binding>>) {
        self.binding = binding;
    }

    pub(super) fn set_content_type(&mut self, content_type: &str) {
        self.json_response = self.managed()
            && content_type
                .split(';')
                .next()
                .is_some_and(|v| v.trim().eq_ignore_ascii_case("application/json"));
    }

    pub(super) fn managed(&self) -> bool {
        self.metadata.as_ref().is_some_and(|m| m.origin.is_some())
    }

    pub(super) fn observe(&mut self, chunk: &[u8]) {
        if self.managed()
            && (self.managed_failed
                || self
                    .pending
                    .len()
                    .saturating_add(self.data.len())
                    .saturating_add(chunk.len())
                    > MAX_OBSERVED_FRAME_BYTES)
        {
            self.managed_failed = true;
            self.pending.clear();
            self.data.clear();
            return;
        }
        if self.json_response {
            self.pending.extend_from_slice(chunk);
            return;
        }
        if !self.managed() && !super::is_responses_path(&self.input.path) {
            return;
        }
        self.pending.extend_from_slice(chunk);
        while let Some(newline) = self.pending.iter().position(|byte| *byte == b'\n') {
            let mut line = self.pending.drain(..=newline).collect::<Vec<_>>();
            let _ = line.pop();
            if line.last() == Some(&b'\r') {
                let _ = line.pop();
            }
            self.observe_line(&line);
        }
    }

    fn observe_line(&mut self, line: &[u8]) {
        if line.is_empty() {
            self.observe_event();
            return;
        }
        let Some(data) = line.strip_prefix(b"data:") else {
            return;
        };
        let data = data.strip_prefix(b" ").unwrap_or(data);
        if !self.data.is_empty() {
            self.data.push(b'\n');
        }
        self.data.extend_from_slice(data);
    }

    fn observe_event(&mut self) {
        let data = mem::take(&mut self.data);
        if data.is_empty() {
            return;
        }
        if data == b"[DONE]" {
            if !self.managed() {
                self.terminal_seen = true;
            }
            return;
        }
        let Ok(value) = serde_json::from_slice::<serde_json::Value>(&data) else {
            self.managed_failed |= self.managed();
            return;
        };
        if self.managed() {
            self.observe_managed(&value);
            return;
        }
        let Some(event_type) = value.get("type").and_then(serde_json::Value::as_str) else {
            return;
        };
        if self.first_frame_at.is_none() {
            self.first_frame_at = Some(Instant::now());
        }
        if matches!(
            event_type,
            "response.completed"
                | "response.done"
                | "response.failed"
                | "response.incomplete"
                | "response.cancelled"
                | "response.canceled"
                | "error"
        ) {
            self.terminal_seen = true;
        }
        if is_first_output_event_type(event_type) {
            self.first_token_at = Some(Instant::now());
        }
    }

    fn observe_managed(&mut self, value: &serde_json::Value) {
        use crate::routing::ApiFormat;
        self.first_frame_at.get_or_insert_with(Instant::now);
        let kind = value
            .get("type")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default();
        self.managed_failed |= value.get("error").is_some_and(|err| !err.is_null())
            || matches!(
                kind,
                "error"
                    | "response.failed"
                    | "response.incomplete"
                    | "response.cancelled"
                    | "response.canceled"
            );
        if let Some(origin) = self.metadata.as_ref().and_then(|m| m.origin.as_ref()) {
            if origin.api_format == ApiFormat::OpenAiResponses {
                let response = value.get("response").unwrap_or(value);
                self.managed_failed |= response
                    .get("status")
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(|status| {
                        matches!(status, "failed" | "incomplete" | "cancelled" | "canceled")
                    });
                if let Some(id) = response
                    .get("id")
                    .and_then(serde_json::Value::as_str)
                    .filter(|id| id.len() <= 512)
                {
                    self.response_id = Some(id.to_owned());
                }
            }
            self.terminal_seen |= match origin.api_format {
                ApiFormat::OpenAiResponses => {
                    matches!(kind, "response.completed" | "response.done")
                        || (self.json_response
                            && value.get("status").is_some_and(|v| v == "completed"))
                }
                ApiFormat::OpenAiChat => value
                    .pointer("/choices/0/finish_reason")
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(|s| !s.trim().is_empty() && s != "null"),
                ApiFormat::Anthropic => {
                    kind == "message_stop"
                        || (self.json_response
                            && kind == "message"
                            && value
                                .get("stop_reason")
                                .is_some_and(serde_json::Value::is_string))
                }
                ApiFormat::GeminiNative => value
                    .pointer("/candidates/0/finishReason")
                    .is_some_and(serde_json::Value::is_string),
            };
        }
        if is_first_output_event_type(kind)
            || kind == "content_block_delta"
            || value.pointer("/choices/0/delta/content").is_some()
            || value.pointer("/candidates/0/content").is_some()
        {
            self.first_token_at.get_or_insert_with(Instant::now);
        }
    }

    pub(super) fn finish(&mut self) {
        if let Some(control) = &self.input.control {
            if control.is_cancelled() {
                self.finish_with(
                    REQUEST_CANCELLED_STATUS,
                    Some("request cancelled by client"),
                );
                return;
            }
            match control.stream_failure() {
                1 => {
                    self.finish_with(
                        502,
                        Some("HTTP stream ended before terminal response event"),
                    );
                    return;
                }
                2 => {
                    self.finish_with(502, Some("HTTP response stream failed"));
                    return;
                }
                _ => {}
            }
            if !control.is_completed() {
                return;
            }
        }
        let failure_reason = self.input.failure_reason.clone();
        self.finish_with(self.input.status, failure_reason.as_deref());
    }

    #[cfg(test)]
    pub(super) fn finish_stream_error(&mut self) {
        if let Some(control) = &self.input.control {
            control.fail_stream_error();
            self.finish();
        } else {
            self.finish_with(502, Some("HTTP response stream failed"));
        }
    }

    pub(super) fn finish_stream_error_from_reqwest(&mut self, error: &reqwest::Error) {
        if let Some(control) = &self.input.control {
            control.fail_stream_error();
        }
        let stage = network_diagnostics::classify_stream_error(error);
        self.finish_with(502, Some(network_diagnostics::failure_reason(stage)));
    }

    pub(super) fn finish_stream_end(&mut self) {
        if self.managed() && self.input.control.is_none() {
            if !(200..300).contains(&self.input.status)
                || self.input.path.ends_with("/count_tokens")
                || self.input.path.ends_with(":countTokens")
                || self.input.path.ends_with("/compact")
            {
                self.finish();
                return;
            }
            if self.json_response {
                if let Ok(body) = serde_json::from_slice(&self.pending) {
                    self.observe_managed(&body);
                }
            } else {
                let last = mem::take(&mut self.pending);
                self.observe_line(&last);
                self.observe_event();
            }
            self.finish_managed_response();
            return;
        }
        if self.input.control.is_some() {
            self.finish();
            return;
        }
        if super::is_responses_path(&self.input.path) && !self.terminal_seen {
            self.finish_with(
                502,
                Some("HTTP stream ended before terminal response event"),
            );
        } else {
            self.finish();
        }
    }

    fn finish_managed_response(&mut self) {
        if self.managed_failed || !self.terminal_seen {
            self.finish_with(502, Some("No successful terminal event"));
            return;
        }
        if let (Some(binding), Some(id), Some(model)) = (
            &self.binding,
            self.response_id.as_deref(),
            self.metadata.as_ref().and_then(|m| m.model.as_deref()),
        ) {
            binding.completed(model, id);
        }
        self.finish();
    }

    fn finish_with(&mut self, status: u16, failure_reason: Option<&str>) {
        if self.recorded {
            return;
        }
        self.recorded = true;
        if let Some(control) = &self.input.control {
            if !control.claim_recording() {
                return;
            }
        }
        let duration_ms = Some(elapsed_ms(self.input.started_at, Instant::now()));
        let first_frame_ms = self
            .first_frame_at
            .map(|first_frame_at| elapsed_ms(self.input.started_at, first_frame_at));
        let first_token_ms = self
            .first_token_at
            .map(|first_token_at| elapsed_ms(self.input.started_at, first_token_at));
        self.input
            .metrics
            .record_http_with_first_frame_timing_and_metadata(
                HttpRequestMetric {
                    path: &self.input.path,
                    status,
                    raw_bytes: usize::try_from(self.input.raw_bytes).unwrap_or(usize::MAX),
                    sent_bytes: usize::try_from(self.input.sent_bytes).unwrap_or(usize::MAX),
                    compressed: self.input.compressed,
                    result: self.input.traffic.result,
                    route: self.input.traffic.route,
                    failure_reason,
                },
                first_frame_ms,
                first_token_ms,
                duration_ms,
                self.metadata.clone(),
            );
    }
}

impl Drop for HttpTiming {
    fn drop(&mut self) {
        if self.recorded {
            return;
        }
        if self.managed() && self.input.control.is_none() && (200..300).contains(&self.input.status)
        {
            // Pi stops reading at the protocol terminator, often before HTTP EOF.
            // Only trust complete events already parsed, never a partial trailing frame.
            if self.terminal_seen || self.managed_failed {
                self.finish_managed_response();
                return;
            }
            self.finish_with(
                REQUEST_CANCELLED_STATUS,
                Some("request cancelled by client"),
            );
            return;
        }
        self.finish();
    }
}

pub(super) fn elapsed_ms(started_at: Instant, finished_at: Instant) -> u64 {
    u64::try_from(finished_at.duration_since(started_at).as_millis()).unwrap_or(u64::MAX)
}

pub(super) fn instrument_http_stream<S>(
    stream: S,
    timing: HttpTiming,
) -> impl Stream<Item = Result<Bytes, std::io::Error>> + Send
where
    S: Stream<Item = Result<Bytes, reqwest::Error>> + Send + 'static,
{
    futures_util::stream::unfold(
        (Box::pin(stream), timing),
        |(mut stream, mut timing)| async move {
            match stream.as_mut().next().await {
                Some(Ok(chunk)) => {
                    timing.observe(&chunk);
                    Some((Ok(chunk), (stream, timing)))
                }
                Some(Err(error)) => {
                    let failure_stage = network_diagnostics::classify_stream_error(&error);
                    timing.finish_stream_error_from_reqwest(&error);
                    Some((
                        Err(std::io::Error::other(network_diagnostics::failure_reason(
                            failure_stage,
                        ))),
                        (stream, timing),
                    ))
                }
                None => {
                    timing.finish_stream_end();
                    None
                }
            }
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn observation_redacts_and_rejects_false_success() -> Result<(), Box<dyn std::error::Error>> {
        let metrics = Arc::new(Metrics::default());
        let observed = |status,
                        kind: &str,
                        body: &str,
                        cancel: bool|
         -> Result<(), Box<dyn std::error::Error>> {
            let mut timing = HttpTiming::new(HttpTimingInput {
                metrics: metrics.clone(),
                started_at: Instant::now(),
                path: "/v1/chat/completions".into(),
                status,
                raw_bytes: 9,
                sent_bytes: 9,
                compressed: false,
                traffic: HttpTraffic::DIRECT,
                failure_reason: None,
                control: None,
            });
            timing.set_metadata(crate::proxy::traffic::RequestMetadata{
                model:Some("writer".into()),
                origin:Some(serde_json::from_value(json!({"agent":"pi","targetId":"test","upstreamId":"fixture","version":"v1","apiFormat":"openai_chat"}))?),
                platform_request_id:Some("private-server-id".into()),
                ..Default::default()
            });
            timing.set_content_type(kind);
            timing.observe(body.as_bytes());
            if !cancel {
                timing.finish_stream_end();
            }
            Ok(())
        };
        observed(200, "text/event-stream", "data: [DONE]\n\n", false)?;
        observed(
            200,
            "text/event-stream",
            "data: {\"error\":{\"message\":\"private-body\"}}\n\ndata: [DONE]\n\n",
            false,
        )?;
        observed(
            200,
            "text/event-stream",
            "data: {\"choices\":[{\"delta\":{\"content\":\"output\"}}]}\n\n",
            true,
        )?;
        observed(403, "application/json", r#"{"error":"private-key"}"#, false)?;
        observed(
            200,
            "application/json",
            r#"{"choices":[{"finish_reason":"stop"}]}"#,
            false,
        )?;
        for body in [
            "data: {\"choices\":[{\"finish_reason\":\"tool_calls\"}]}\r\n\r\ndata: [DONE]\r\n\r\n",
            "data: {\"choices\":[{\"finish_reason\":\"stop\"}]}\n\n",
            "data: {\"choices\":[{\"finish_reason\":\"stop\"}]}",
            "data: {\"choices\":[{\"finish_reason\":\"stop\"}]}\n\ndata: {\"error\":\"private-error\"}\n\n",
        ] {
            observed(200, "text/event-stream", body, true)?;
        }
        observed(429, "application/json", "", true)?;
        let events = json!(metrics.traffic_snapshot().recent_requests);
        assert!(!events.to_string().contains("private-"));
        let codes: Vec<_> = events
            .as_array()
            .ok_or("events")?
            .iter()
            .map(|r| r["status"].as_u64().unwrap_or_default())
            .collect();
        assert_eq!(codes, [502, 502, 499, 403, 200, 200, 200, 499, 502, 429]);
        assert_eq!(
            events.pointer("/2/failureStage"),
            Some(&json!("clientClosed"))
        );
        for index in 4..=6 {
            assert_eq!(
                events.pointer(&format!("/{index}/result")),
                Some(&json!("success"))
            );
        }
        Ok(())
    }
}
