//! Call audit and opt-in dialogue capture, independent of provider session continuity.
use super::{
    execution::{self, Persistence},
    now, ResponseMetadata,
};
use axum::{body::Body, response::Response};
use futures_util::StreamExt;
use localmux_adapter_sdk::FinishReason;
use localmux_storage::CallRecord;
use sqlx::SqlitePool;
use std::sync::{Arc, Mutex};
use tokio::time::Instant;

#[derive(Clone)]
pub(crate) struct Call {
    record: Option<Arc<Mutex<CallRecord>>>,
    pool: SqlitePool,
    capture: Arc<tokio::sync::Mutex<Option<ContentCapture>>>,
    budget: super::execution::ExecutionBudget,
    mapping: Arc<Mutex<Option<PendingMapping>>>,
    permit: Arc<Mutex<Option<super::AgentPermit>>>,
}
#[derive(Clone)]
struct PendingMapping {
    mapping: localmux_storage::NewResponseMapping,
    connection: super::Connection,
}

struct ContentCapture {
    generation: i64,
    raw_answer: String,
    last_sanitized: Option<String>,
    #[cfg(test)]
    measured_payload_bytes: usize,
    #[cfg(test)]
    measured_writes: usize,
}
fn redact_value(value: &serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::String(text) => localmux_telemetry::redact_credentials(text).into(),
        serde_json::Value::Array(items) => items.iter().map(redact_value).collect(),
        serde_json::Value::Object(items) => items
            .iter()
            .map(|(key, value)| {
                let sensitive = matches!(
                    key.to_ascii_lowercase().replace(['_', '-'], "").as_str(),
                    "authorization"
                        | "apikey"
                        | "accesstoken"
                        | "refreshtoken"
                        | "password"
                        | "cookie"
                );
                (
                    key.clone(),
                    if sensitive {
                        "[REDACTED]".into()
                    } else {
                        redact_value(value)
                    },
                )
            })
            .collect(),
        _ => value.clone(),
    }
}
impl Call {
    pub fn hold_permit(&self, permit: Option<super::AgentPermit>) {
        *self.permit.lock().unwrap() = permit;
    }
    pub fn stage_mapping(
        &self,
        mapping: localmux_storage::NewResponseMapping,
        connection: &super::Connection,
    ) {
        *self.mapping.lock().unwrap() = Some(PendingMapping {
            mapping,
            connection: connection.clone(),
        });
    }
    pub fn budget(&self) -> super::execution::ExecutionBudget {
        self.budget.clone()
    }
    pub async fn request(&self, messages: &serde_json::Value) -> anyhow::Result<()> {
        let Some(record) = &self.record else {
            self.budget.metrics.lock().unwrap().body_recording_enabled = Some(false);
            return Ok(());
        };
        let generation = self
            .budget
            .recording_generation
            .map_err(|_| anyhow::anyhow!("Recording settings unavailable"))?;
        let mut started = false;
        if let Some(generation) = generation {
            let id = record.lock().unwrap().id.clone();
            started = localmux_storage::start_content(
                &self.pool,
                &id,
                generation,
                &redact_value(messages).to_string(),
            )
            .await?;
            if started {
                *self.capture.lock().await = Some(ContentCapture {
                    generation,
                    raw_answer: String::new(),
                    last_sanitized: None,
                    #[cfg(test)]
                    measured_payload_bytes: 0,
                    #[cfg(test)]
                    measured_writes: 0,
                });
            }
        }
        self.budget.metrics.lock().unwrap().body_recording_enabled = Some(started);
        Ok(())
    }
    pub fn first_output(&self, delta: &str) {
        if !delta.is_empty() {
            self.budget
                .metrics
                .lock()
                .unwrap()
                .first_output_ms
                .get_or_insert(self.budget.elapsed_ms());
        }
    }
    pub fn normalization(&self, value: Option<&str>) {
        self.budget.metrics.lock().unwrap().normalization = value
            .filter(|v| *v == "leading_instructions_v1")
            .map(str::to_owned);
    }
    pub async fn answer(&self, delta: &str) -> anyhow::Result<()> {
        {
            let mut metrics = self.budget.metrics.lock().unwrap();
            metrics.output_text_bytes = Some(
                metrics
                    .output_text_bytes
                    .unwrap_or(0)
                    .saturating_add(delta.len() as u64),
            );
        }
        let mut capture = self.capture.lock().await;
        let Some(content) = capture.as_mut() else {
            return Ok(());
        };
        let previous_raw_len = content.raw_answer.len();
        content.raw_answer.push_str(delta);
        let id = self.record.as_ref().unwrap().lock().unwrap().id.clone();
        // Re-evaluate the full text so a credential completed by this delta can
        // replace an earlier suffix. Commit the exact sanitized snapshot before forwarding.
        let safe = localmux_telemetry::redact_credentials_snapshot(&content.raw_answer);
        let previous = content
            .last_sanitized
            .as_deref()
            .unwrap_or(&content.raw_answer[..previous_raw_len]);
        let append = (content.last_sanitized.is_none()
            && matches!(&safe, std::borrow::Cow::Borrowed(_)))
            || safe.starts_with(previous);
        let write = if append {
            &safe[previous.len()..]
        } else {
            safe.as_ref()
        };
        #[cfg(test)]
        {
            content.measured_payload_bytes += write.len();
            content.measured_writes += 1;
        }
        match localmux_storage::write_content_answer(
            &self.pool,
            &id,
            content.generation,
            write,
            append,
        )
        .await
        {
            Ok(true) => {
                content.last_sanitized = match safe {
                    std::borrow::Cow::Owned(text) => Some(text),
                    std::borrow::Cow::Borrowed(_) => None,
                };
            }
            Ok(false) => *capture = None,
            Err(error) => {
                content.raw_answer.truncate(previous_raw_len);
                return Err(error);
            }
        }
        Ok(())
    }
    fn terminal(&self) -> bool {
        self.record
            .as_ref()
            .is_some_and(|record| record.lock().unwrap().status != "in_progress")
    }
    pub fn target(&self, model: &str, adapter: &str, response: &str, conversation: Option<&str>) {
        if !response.is_empty() {
            *self.budget.response_id.lock().unwrap() = Some(response.into());
        }
        if let Some(record) = &self.record {
            let mut record = record.lock().unwrap();
            record.resolved_model = Some(safe_model(model));
            record.adapter_id = Some(safe_model(adapter));
            if !response.is_empty() {
                record.response_id = Some(response.to_owned());
            }
            record.conversation_id = conversation.map(str::to_owned);
        }
    }
    pub fn metadata(&self, metadata: &ResponseMetadata) {
        let metadata = metadata.clone().validated();
        let mut metrics = self.budget.metrics.lock().unwrap();
        metrics.finish_source = metadata.finish_source.clone();
        metrics.actual_model_source = metadata.actual_model_source.clone();
        metrics.usage_source = None;
        metrics.usage_scope = None;
        metrics.usage_status = Some("unknown".into());
        metrics.reported_input_tokens = None;
        metrics.reported_cached_input_tokens = None;
        if let Some(usage) = &metadata.usage {
            metrics.usage_source =
                (usage.source == "provider_reported").then(|| "provider_reported".into());
            metrics.usage_scope = matches!(usage.scope.as_str(), "request" | "last_turn")
                .then(|| usage.scope.clone());
            metrics.usage_status = Some("provider_reported".into());
            metrics.reported_input_tokens = usage.input_tokens;
            metrics.reported_cached_input_tokens = usage.cached_input_tokens;
        }
        drop(metrics);
        if let Some(record) = &self.record {
            let mut record = record.lock().unwrap();
            record.finish_reason = Some(
                match metadata.finish_reason {
                    FinishReason::Stop => "stop",
                    FinishReason::Length => "length",
                    FinishReason::ContentFilter => "content_filter",
                    FinishReason::Cancelled => "cancelled",
                    FinishReason::Unknown => "unknown",
                }
                .into(),
            );
            record.actual_model = metadata.actual_model.as_deref().map(safe_model);
            record.input_tokens = None;
            record.output_tokens = None;
            record.total_tokens = None;
            if let Some(usage) = &metadata.usage {
                record.input_tokens = usage.input_tokens.and_then(|n| i64::try_from(n).ok());
                record.output_tokens = usage.output_tokens.and_then(|n| i64::try_from(n).ok());
                record.total_tokens = usage.total_tokens.and_then(|n| i64::try_from(n).ok());
            }
        }
    }
    pub fn result(&self, metadata: &ResponseMetadata) {
        self.budget.response_ready();
        let metadata = metadata.clone().validated();
        if self.budget().expired() {
            self.fail("LMX_PROCESS_TIMEOUT");
            return;
        }
        if self.terminal() {
            return;
        }
        self.metadata(&metadata);
        let mut metrics = self.budget.metrics.lock().unwrap();
        metrics.outcome = Some(
            match metadata.finish_reason {
                FinishReason::Length => "INCOMPLETE",
                FinishReason::ContentFilter => "PARTIAL",
                FinishReason::Cancelled => "CANCELLED",
                _ => "DIRECT_COMPLETED",
            }
            .into(),
        );
        drop(metrics);
        if let Some(record) = &self.record {
            record.lock().unwrap().status = match metadata.finish_reason {
                FinishReason::Length => "truncated",
                FinishReason::ContentFilter => "filtered",
                FinishReason::Cancelled => "cancelled",
                _ => "completed",
            }
            .into();
        }
    }
    pub fn fail(&self, code: &str) {
        {
            let mut metrics = self.budget.metrics.lock().unwrap();
            metrics.outcome = Some(
                if code == "LMX_STREAM_INTERRUPTED" {
                    "UNKNOWN_TERMINATION"
                } else {
                    "ERROR"
                }
                .into(),
            );
            if code == "LMX_PROCESS_TIMEOUT" {
                metrics.cancel_requested = true;
            }
        }
        if let Some(record) = &self.record {
            let mut record = record.lock().unwrap();
            record.status = match code {
                "LMX_PROCESS_TIMEOUT" => "timeout",
                "LMX_STREAM_INTERRUPTED" => "interrupted",
                _ => "failed",
            }
            .into();
            // Never persist upstream free text or arbitrary caller-provided strings.
            record.error_code = Some(
                if code.starts_with("LMX_")
                    && code.len() < 80
                    && code.bytes().all(|b| b.is_ascii_uppercase() || b == b'_')
                {
                    code
                } else {
                    "LMX_INTERNAL_ERROR"
                }
                .into(),
            );
        }
    }
}
pub(super) fn safe_model(value: &str) -> String {
    if !value.is_empty()
        && value.len() <= 160
        && !value.starts_with("lmx_")
        && !value.starts_with("sk-")
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/_.:-".contains(&b))
    {
        value.into()
    } else {
        "[invalid model]".into()
    }
}

pub(crate) struct CallGuard {
    call: Call,
    pool: SqlitePool,
    start: Instant,
    persisted: bool,
}
impl CallGuard {
    pub async fn start(
        pool: &SqlitePool,
        owner: Option<&str>,
        source: &str,
        endpoint: &str,
        model: &str,
        streamed: bool,
        store: bool,
    ) -> anyhow::Result<Self> {
        let record = if store {
            let record = CallRecord {
                sequence: 0,
                id: format!("call_{}", uuid::Uuid::new_v4().simple()),
                owner_key_id: owner.map(str::to_owned),
                source: source.into(),
                endpoint: endpoint.into(),
                requested_model: safe_model(model),
                resolved_model: None,
                adapter_id: None,
                response_id: None,
                conversation_id: None,
                streamed,
                started_at: now(),
                finished_at: None,
                elapsed_ms: None,
                status: "in_progress".into(),
                error_code: None,
                finish_reason: None,
                actual_model: None,
                input_tokens: None,
                output_tokens: None,
                total_tokens: None,
                request_id: None,
                diagnostics: None,
            };
            Some(Arc::new(Mutex::new(record)))
        } else {
            None
        };
        let call = Call {
            record,
            pool: pool.clone(),
            capture: Default::default(),
            budget: Default::default(),
            mapping: Default::default(),
            permit: Default::default(),
        };
        let guard = Self {
            call,
            pool: pool.clone(),
            start: Instant::now(),
            persisted: false,
        };
        if let Some(record) = guard.snapshot() {
            localmux_storage::start_call(pool, &record).await?;
        }
        Ok(guard)
    }
    pub fn with_budget(mut self, budget: super::execution::ExecutionBudget) -> Self {
        self.start = budget.accepted;
        budget.persistence(if self.call.record.is_some() {
            Persistence::Pending
        } else {
            Persistence::Skipped
        });
        self.call.budget = budget;
        self
    }
    pub fn call(&self) -> Call {
        self.call.clone()
    }
    fn snapshot(&self) -> Option<CallRecord> {
        self.call.record.as_ref().map(|record| {
            let mut record = record.lock().unwrap().clone();
            if self.call.budget().expired()
                && matches!(record.status.as_str(), "in_progress" | "completed")
            {
                record.status = "timeout".into();
                record.error_code = Some("LMX_PROCESS_TIMEOUT".into());
            }
            if record.status == "in_progress" {
                record.status = if self.call.budget().expired() {
                    record.error_code = Some("LMX_PROCESS_TIMEOUT".into());
                    "timeout"
                } else {
                    "cancelled"
                }
                .into();
            }
            record.request_id = Some(self.call.budget().request_id.clone());
            let mut diagnostics = self.call.budget().snapshot();
            if record.status == "cancelled" {
                diagnostics.cancel_requested = true;
                diagnostics.outcome = Some("CANCELLED".into());
            }
            if record.status == "timeout" {
                diagnostics.cancel_requested = true;
                diagnostics.reason_code.get_or_insert(
                    if self.call.budget().expired() {
                        "overall_deadline"
                    } else {
                        "timeout_unknown"
                    }
                    .into(),
                );
                if diagnostics.timeout_layer.is_none() {
                    diagnostics.timeout_layer = Some(
                        if self.call.budget().expired() {
                            "gateway_overall"
                        } else {
                            "unknown"
                        }
                        .into(),
                    );
                    if self.call.budget().expired() {
                        diagnostics.timeout_limit_ms =
                            Some(super::REQUEST_TIMEOUT.as_millis() as u64);
                    }
                }
            }
            record.diagnostics = Some(sqlx::types::Json(diagnostics));
            record.finished_at = Some(now());
            record.elapsed_ms = Some(self.start.elapsed().as_millis().min(i64::MAX as u128) as i64);
            record
        })
    }
    pub async fn persist(&mut self) -> anyhow::Result<()> {
        let _finalize_timer = self
            .call
            .budget()
            .measure(super::execution::Phase::Finalize);
        if let Some(record) = self.snapshot() {
            let mapping = self
                .call
                .mapping
                .lock()
                .unwrap()
                .clone()
                .filter(|_| record.status == "completed");
            if let Err(error) = localmux_storage::finish_call_with_mapping(
                &self.pool,
                &record,
                mapping.as_ref().map(|pending| &pending.mapping),
            )
            .await
            {
                self.call.budget.persistence(Persistence::Failed);
                self.call.fail("LMX_INTERNAL_ERROR");
                self.call.mapping.lock().unwrap().take();
                return Err(error);
            }
            self.call.budget.persistence_committed(matches!(
                record.status.as_str(),
                "completed" | "truncated" | "filtered" | "cancelled"
            ));
            if let Some(PendingMapping {
                mapping,
                connection,
            }) = mapping
            {
                connection.remember_response(mapping);
            }
        }
        self.persisted = true;
        Ok(())
    }
    fn persistence_failure_frame(&self) -> axum::body::Bytes {
        let responses = self
            .call
            .record
            .as_ref()
            .is_some_and(|record| record.lock().unwrap().endpoint == "responses");
        execution::failure_frame(
            &self.call.budget,
            responses,
            serde_json::json!({
                "type":"localmux_error","code":"LMX_INTERNAL_ERROR","error_code":"LMX_INTERNAL_ERROR",
                "message":"Call record persistence failed", "request_id":self.call.budget.request_id
            }),
            false,
        )
    }

    pub async fn response(mut self, response: Response) -> Response {
        self.call.budget.metrics.lock().unwrap().http_status = Some(response.status().as_u16());
        if self.call.record.is_none() {
            self.persisted = true;
            return response;
        }
        if !response.status().is_success() {
            let (parts, body) = response.into_parts();
            let bytes = axum::body::to_bytes(body, 64 * 1024)
                .await
                .unwrap_or_default();
            let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap_or_default();
            if let Some(reason) = value["error"]["reason_code"].as_str() {
                if matches!(
                    reason,
                    "conflict"
                        | "out_of_range"
                        | "not_implemented"
                        | "unknown_constraints"
                        | "guarantee_unverified"
                        | "non_leading_instruction"
                        | "role_priority_unmapped"
                        | "role_or_history_unmapped"
                        | "unsupported"
                        | "stream_required"
                        | "malformed_format"
                        | "evidence_expired_or_undated"
                        | "agent_queue_timeout"
                        | "overall_deadline"
                ) {
                    self.call.budget.metrics.lock().unwrap().reason_code = Some(reason.into());
                }
            }
            self.call.fail(
                value["error"]["code"]
                    .as_str()
                    .unwrap_or("LMX_INTERNAL_ERROR"),
            );
            if self.persist().await.is_err() {
                return persistence_error();
            }
            return Response::from_parts(parts, Body::from(bytes));
        }
        if response.headers().get("content-type").is_some_and(|v| {
            v.to_str()
                .unwrap_or_default()
                .starts_with("text/event-stream")
        }) {
            let (parts, body) = response.into_parts();
            // Own the guard outside the inner generator, including an unpolled body.
            let mut data = body.into_data_stream();
            let stream = async_stream::stream! {
                let mut guard = self;
                while let Some(frame) = data.next().await {
                    if frame.is_err() { guard.call.fail("LMX_STREAM_INTERRUPTED"); }
                    if let Ok(bytes) = &frame { let mut metrics = guard.call.budget.metrics.lock().unwrap(); metrics.response_bytes = Some(metrics.response_bytes.unwrap_or(0).saturating_add(bytes.len() as u64)); metrics.response_bytes_scope = Some("through_first_terminal_frame".into()); }
                    // Persist a known terminal result before forwarding its terminal frame.
                    // SDKs may stop polling immediately after completed / [DONE].
                    if !guard.persisted && guard.call.terminal() && guard.persist().await.is_err() {
                        yield Ok(guard.persistence_failure_frame());
                        return;
                    }
                    yield frame;
                }
                if !guard.persisted && guard.persist().await.is_err() {
                    yield Ok(guard.persistence_failure_frame());
                }
            };
            Response::from_parts(parts, Body::from_stream(stream))
        } else {
            let (parts, body) = response.into_parts();
            let bytes = match axum::body::to_bytes(body, 16 * 1024 * 1024).await {
                Ok(bytes) => bytes,
                Err(_) => {
                    self.call.fail("LMX_INTERNAL_ERROR");
                    return persistence_error();
                }
            };
            {
                let mut metrics = self.call.budget.metrics.lock().unwrap();
                metrics.response_bytes = Some(bytes.len() as u64);
                metrics.response_bytes_scope = Some("buffered_body".into());
            }
            if self.persist().await.is_err() {
                return persistence_error();
            }
            Response::from_parts(parts, Body::from(bytes))
        }
    }
}
impl Drop for CallGuard {
    fn drop(&mut self) {
        if self.persisted {
            return;
        }
        if self.call.mapping.lock().unwrap().is_some() {
            self.call.fail("LMX_STREAM_INTERRUPTED");
        }
        if let (Some(record), Ok(runtime)) =
            (self.snapshot(), tokio::runtime::Handle::try_current())
        {
            let pool = self.pool.clone();
            runtime.spawn(async move {
                if localmux_storage::finish_call(&pool, &record).await.is_err() {
                    eprintln!("LocalAiMux call record persistence failed");
                }
            });
        }
    }
}
pub(crate) fn persistence_error() -> Response {
    super::error(
        axum::http::StatusCode::INTERNAL_SERVER_ERROR,
        "LMX_INTERNAL_ERROR",
        "Call record persistence failed",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn enabling_after_metadata_insert_does_not_capture_the_old_request() {
        let pool = localmux_storage::open_memory().await.unwrap();
        let mut budget = super::super::execution::ExecutionBudget::default();
        budget.snapshot_recording(&pool).await;
        let mut guard = CallGuard::start(&pool, None, "api", "chat", "mock/echo", false, true)
            .await
            .unwrap()
            .with_budget(budget);
        let records = localmux_storage::list_calls(&pool, &Default::default())
            .await
            .unwrap();
        assert_eq!(records.len(), 1);
        let record = &records[0];
        assert_eq!(record.status, "in_progress");
        assert!(localmux_storage::call_content(&pool, &record.id)
            .await
            .unwrap()
            .is_none());

        localmux_storage::set_recording(&pool, true).await.unwrap();
        guard
            .call()
            .request(&serde_json::json!([{"role":"user","content":"x"}]))
            .await
            .unwrap();
        guard.persist().await.unwrap();
        assert!(localmux_storage::call_content(&pool, &record.id)
            .await
            .unwrap()
            .is_none());
        let records = localmux_storage::list_calls(&pool, &Default::default())
            .await
            .unwrap();
        assert_eq!(records[0].status, "cancelled");
    }

    #[tokio::test]
    async fn suffix_writes_replace_prior_text_when_a_redaction_changes() {
        let pool = localmux_storage::open_memory().await.unwrap();
        localmux_storage::set_recording(&pool, true).await.unwrap();
        let mut budget = execution::ExecutionBudget::default();
        budget.snapshot_recording(&pool).await;
        let mut guard = CallGuard::start(&pool, None, "api", "chat", "mock/echo", true, true)
            .await
            .unwrap()
            .with_budget(budget);
        let call = guard.call();
        call.request(&serde_json::json!([{"role":"user","content":"fixture"}]))
            .await
            .unwrap();
        let id = guard.snapshot().unwrap().id;
        let mut raw = String::new();
        for delta in [
            "前缀\0😀 ",
            "api_key",
            "=synthetic",
            " 保留 ",
            " lmx_",
            "hidden",
            " 结束",
        ] {
            raw.push_str(delta);
            call.answer(delta).await.unwrap();
            let body = localmux_storage::call_content(&pool, &id)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(body.answer, localmux_telemetry::redact_credentials(&raw));
        }
        guard.persist().await.unwrap();
        let body = localmux_storage::call_content(&pool, &id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(body.state, "partial");
        assert!(body.answer.contains("前缀\0😀"));
        assert!(!body.answer.contains("synthetic"));
        assert!(!body.answer.contains("hidden"));
    }

    #[tokio::test]
    async fn full_unicode_dialogue_is_not_silently_truncated() {
        let pool = localmux_storage::open_memory().await.unwrap();
        localmux_storage::set_recording(&pool, true).await.unwrap();
        let mut budget = super::super::execution::ExecutionBudget::default();
        budget.snapshot_recording(&pool).await;
        let mut guard = CallGuard::start(&pool, None, "api", "chat", "mock/echo", true, true)
            .await
            .unwrap()
            .with_budget(budget);
        let input = "完整原文\n".repeat(5000);
        let output = "完整模型回答😀\n".repeat(8000);
        guard
            .call()
            .request(&serde_json::json!([{"role":"user","content":input}]))
            .await
            .unwrap();
        guard.call().answer(&output).await.unwrap();
        guard.call().result(&ResponseMetadata::default());
        guard.persist().await.unwrap();
        let id = guard.snapshot().unwrap().id;
        let body = localmux_storage::call_content(&pool, &id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(body.messages[0]["content"], input);
        assert_eq!(body.answer, output);
        assert_eq!(body.state, "complete");
    }

    #[test]
    fn nested_and_camel_case_credentials_are_redacted_without_losing_other_dialogue() {
        let safe = redact_value(
            &serde_json::json!([{ "role":"user", "content":{ "accessToken":"HIDDEN_ACCESS", "refresh-token":"HIDDEN_REFRESH", "apiKey":"HIDDEN_KEY", "nested":["user@example.com", "Bearer HIDDEN_BEARER"], "normal":"保留普通内容" } }]),
        );
        let encoded = safe.to_string();
        for value in [
            "HIDDEN_ACCESS",
            "HIDDEN_REFRESH",
            "HIDDEN_KEY",
            "HIDDEN_BEARER",
        ] {
            assert!(!encoded.contains(value));
        }
        assert!(encoded.contains("user@example.com"));
        assert!(encoded.contains("保留普通内容"));
    }

    #[tokio::test]
    async fn terminal_write_failure_cannot_be_retried_as_a_success() {
        let pool = localmux_storage::open_memory().await.unwrap();
        let mut guard = CallGuard::start(&pool, None, "api", "chat", "mock/echo", false, true)
            .await
            .unwrap();
        guard.call().result(&ResponseMetadata::default());
        sqlx::query("CREATE TRIGGER refuse_call_finish BEFORE UPDATE ON call_records BEGIN SELECT RAISE(FAIL, 'fixture'); END;")
            .execute(&pool).await.unwrap();
        assert!(guard.persist().await.is_err());
        sqlx::query("DROP TRIGGER refuse_call_finish")
            .execute(&pool)
            .await
            .unwrap();
        guard.persist().await.unwrap();
        let record = localmux_storage::list_calls(&pool, &Default::default())
            .await
            .unwrap()
            .remove(0);
        assert_eq!(record.status, "failed");
        assert_eq!(record.error_code.as_deref(), Some("LMX_INTERNAL_ERROR"));
    }
}

#[cfg(test)]
#[path = "recording_benchmark.rs"]
mod benchmark;
