//! One monotonic budget from HTTP admission, including queue and response consumption.
use axum::response::IntoResponse;
use axum::{body::Body, extract::Request, middleware::Next, response::Response};
use futures_util::StreamExt;
use tokio::time::Instant;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Persistence {
    #[default]
    NotStarted,
    Pending,
    Skipped,
    Committed,
    Failed,
}

#[derive(Clone, Copy, Default)]
struct Progress {
    dispatched: bool,
    generation_finished: bool,
    persistence: Persistence,
    terminal_persisted: bool,
    response_ready: bool,
}

#[derive(Clone)]
pub(crate) struct ExecutionBudget {
    pub accepted: Instant,
    pub cli_idle_timeout: std::time::Duration,
    pub deadline: Instant,
    pub request_id: String,
    pub recording_generation: Result<Option<i64>, ()>,
    progress: std::sync::Arc<std::sync::Mutex<Progress>>,
    pub response_id: std::sync::Arc<std::sync::Mutex<Option<String>>>,
    pub response_sequence: std::sync::Arc<std::sync::atomic::AtomicU64>,
    pub metrics: std::sync::Arc<std::sync::Mutex<localmux_storage::CallDiagnostics>>,
}
impl Default for ExecutionBudget {
    fn default() -> Self {
        let accepted = Instant::now();
        Self {
            accepted,
            cli_idle_timeout: super::STREAM_IDLE_TIMEOUT,
            deadline: accepted + super::REQUEST_TIMEOUT,
            request_id: format!("req_{}", uuid::Uuid::new_v4().simple()),
            recording_generation: Ok(None),
            progress: Default::default(),
            response_id: Default::default(),
            response_sequence: Default::default(),
            metrics: std::sync::Arc::new(std::sync::Mutex::new(
                localmux_storage::CallDiagnostics {
                    accepted_at: Some(super::now()),
                    upstream_cancel_verified: Some("UNKNOWN".into()),
                    ..Default::default()
                },
            )),
        }
    }
}
impl ExecutionBudget {
    pub fn with_cli_idle(seconds: u64) -> Self {
        let value = Self {
            cli_idle_timeout: std::time::Duration::from_secs(seconds),
            ..Default::default()
        };
        value.metrics.lock().unwrap().cli_idle_timeout_seconds = Some(seconds);
        value
    }
    pub async fn snapshot_recording(&mut self, pool: &sqlx::SqlitePool) {
        self.recording_generation = localmux_storage::recording_setting(pool)
            .await
            .map(|setting| setting.enabled.then_some(setting.generation))
            .map_err(|_| ());
    }

    pub fn mark_dispatched(&self) {
        self.progress.lock().unwrap().dispatched = true;
    }

    pub fn generation_finished(&self) {
        self.progress.lock().unwrap().generation_finished = true;
    }

    pub fn response_ready(&self) {
        let mut progress = self.progress.lock().unwrap();
        progress.generation_finished = true;
        progress.response_ready = true;
    }

    pub fn persistence(&self, persistence: Persistence) {
        self.progress.lock().unwrap().persistence = persistence;
    }

    pub fn persistence_committed(&self, terminal_persisted: bool) {
        let mut progress = self.progress.lock().unwrap();
        progress.persistence = Persistence::Committed;
        progress.terminal_persisted = terminal_persisted;
    }

    fn locally_finished(&self) -> bool {
        let progress = self.progress.lock().unwrap();
        progress.response_ready
            && (progress.terminal_persisted || progress.persistence == Persistence::Skipped)
    }

    pub fn annotate_failure(&self, error: &mut serde_json::Value) {
        let progress = self.progress.lock().unwrap();
        error["adapter_dispatched"] = progress.dispatched.into();
        if !progress.dispatched {
            error["upstream_dispatched"] = false.into();
        }
        error["generation_state"] = if progress.generation_finished {
            "finished"
        } else if progress.dispatched {
            "unconfirmed"
        } else {
            "not_dispatched"
        }
        .into();
        error["persistence_state"] = match progress.persistence {
            Persistence::NotStarted => "not_started",
            Persistence::Pending => "pending",
            Persistence::Skipped => "skipped",
            Persistence::Committed => "committed",
            Persistence::Failed => "failed",
        }
        .into();
        error["delivery_state"] = "not_confirmed".into();
        error["retryable"] = false.into();
    }

    pub fn record_timeout(&self, kind: &localmux_adapter_sdk::AdapterError) {
        if let Some(fields) = super::timeout_fields(kind) {
            let mut m = self.metrics.lock().unwrap();
            m.timeout_layer = fields["timeout_layer"].as_str().map(str::to_owned);
            m.timeout_limit_ms = fields["timeout_limit_ms"].as_u64();
            m.reason_code = fields["reason_code"].as_str().map(str::to_owned);
        }
    }
    pub fn timeout_limiting_layer(&self) -> &'static str {
        match self.metrics.lock().unwrap().timeout_layer.as_deref() {
            Some(s) if s.starts_with("gateway_") => "gateway",
            Some("unknown") => "unknown",
            Some(_) => "adapter",
            None => "public_interface",
        }
    }
    pub fn record_deadline(
        &self,
        layer: localmux_adapter_sdk::TimeoutLayer,
        limit: std::time::Duration,
    ) {
        let (layer, limit) = if self.expired() {
            (
                localmux_adapter_sdk::TimeoutLayer::GatewayOverall,
                super::REQUEST_TIMEOUT,
            )
        } else {
            (layer, limit)
        };
        self.record_timeout(&localmux_adapter_sdk::AdapterError::TimeoutAt { layer, limit });
    }
    pub fn timeout_at(
        &self,
        layer: localmux_adapter_sdk::TimeoutLayer,
        limit: std::time::Duration,
    ) -> Response {
        self.record_deadline(layer, limit);
        let m = self.snapshot();
        (axum::http::StatusCode::GATEWAY_TIMEOUT, axum::Json(serde_json::json!({"error":{"message":"Local execution timed out","type":"localmux_error","code":"LMX_PROCESS_TIMEOUT","error_code":"LMX_PROCESS_TIMEOUT","timeout_layer":m.timeout_layer,"timeout_limit_ms":m.timeout_limit_ms,"reason_code":m.reason_code,"limiting_layer":"gateway","retryable":false,"request_id":self.request_id}}))).into_response()
    }

    pub fn next_sequence(&self) -> u64 {
        self.response_sequence
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    }
    pub fn elapsed_ms(&self) -> u64 {
        self.accepted.elapsed().as_millis().min(u64::MAX as u128) as u64
    }
    pub fn measure(&self, phase: Phase) -> PhaseTimer {
        PhaseTimer(self.clone(), Instant::now(), phase)
    }
    pub fn snapshot(&self) -> localmux_storage::CallDiagnostics {
        let mut value = self.metrics.lock().unwrap().clone();
        value.total_elapsed_ms = Some(self.elapsed_ms());
        value
    }
    pub fn child_deadline(&self, limit: std::time::Duration) -> Instant {
        self.deadline.min(Instant::now() + limit)
    }
    pub fn expired(&self) -> bool {
        Instant::now() >= self.deadline
    }
    pub fn timeout_response(&self) -> Response {
        if self.locally_finished() {
            return (
                axum::http::StatusCode::GATEWAY_TIMEOUT,
                axum::Json(serde_json::json!({"error":self.overall_timeout_error()})),
            )
                .into_response();
        }
        self.timeout_at(super::TimeoutLayer::GatewayOverall, super::REQUEST_TIMEOUT)
    }

    fn overall_timeout_error(&self) -> serde_json::Value {
        let delivered_late = self.locally_finished();
        let (code, layer, reason, message) = if delivered_late {
            (
                "LMX_DELIVERY_TIMEOUT",
                "gateway_delivery",
                "client_delivery_deadline",
                "Result reached local completion before the delivery deadline expired",
            )
        } else {
            (
                "LMX_PROCESS_TIMEOUT",
                "gateway_overall",
                "overall_deadline",
                "Request deadline exceeded",
            )
        };
        let mut error = serde_json::json!({"message":message,"type":"localmux_error","code":code,"error_code":code,
            "reason_code":reason,"timeout_layer":layer,"timeout_limit_ms":super::REQUEST_TIMEOUT.as_millis() as u64,
            "limiting_layer":"gateway","request_id":self.request_id});
        self.annotate_failure(&mut error);
        error
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Phase {
    Queue,
    Interval,
    Startup,
    Adapter,
    Finalize,
}
pub(crate) struct PhaseTimer(ExecutionBudget, Instant, Phase);
impl Drop for PhaseTimer {
    fn drop(&mut self) {
        let ms = self.1.elapsed().as_millis().min(u64::MAX as u128) as u64;
        let mut value = self.0.metrics.lock().unwrap();
        match self.2 {
            Phase::Queue => value.queue_wait_ms = Some(ms),
            Phase::Interval => value.interval_wait_ms = Some(ms),
            Phase::Startup => value.adapter_startup_ms = Some(ms),
            Phase::Adapter => value.adapter_ms = Some(ms),
            Phase::Finalize => value.response_finalize_ms = Some(ms),
        }
    }
}

pub(crate) async fn admit(
    axum::extract::State(state): axum::extract::State<super::GatewayState>,
    mut request: Request,
    next: Next,
) -> Response {
    let mut budget = ExecutionBudget::with_cli_idle(state.cli_idle_timeout_seconds());
    let responses = request.uri().path() == "/v1/responses";
    let run = (request.method() == axum::http::Method::POST).then(|| state.begin_run());
    let mut response = match tokio::time::timeout_at(budget.deadline, async {
        if run.is_some() && (responses || request.uri().path() == "/v1/chat/completions") {
            budget.snapshot_recording(&state.pool).await;
        }
        request.extensions_mut().insert(budget.clone());
        next.run(request).await
    })
    .await
    {
        Ok(response) => response,
        Err(_) => budget.timeout_response(),
    };
    if budget.expired() && response.status().is_success() {
        response = budget.timeout_response();
    }
    if !response.status().is_success() {
        let (parts, body) = response.into_parts();
        let bytes = axum::body::to_bytes(body, 64 * 1024)
            .await
            .unwrap_or_default();
        let mut value: serde_json::Value = serde_json::from_slice(&bytes).unwrap_or_default();
        if value["error"].is_object() {
            value["error"]["request_id"] = budget.request_id.clone().into();
            budget.annotate_failure(&mut value["error"]);
            let dispatched = value["error"]["adapter_dispatched"] == true;
            response = Response::from_parts(parts, Body::from(value.to_string()));
            if dispatched {
                response.headers_mut().insert(
                    "x-should-retry",
                    axum::http::HeaderValue::from_static("false"),
                );
            }
        } else {
            response = Response::from_parts(parts, Body::from(bytes));
        }
    }
    response
        .headers_mut()
        .insert("X-Request-ID", budget.request_id.parse().unwrap());
    if !response.headers().get("content-type").is_some_and(|v| {
        v.to_str()
            .unwrap_or_default()
            .starts_with("text/event-stream")
    }) {
        return response;
    }
    let (parts, body) = response.into_parts();
    let mut data = body.into_data_stream();
    // A single buffered frame bounds backpressure; the producer owns all work and its absolute timer.
    let (sender, mut receiver) = tokio::sync::mpsc::channel(1);
    let timed_out = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let task = tokio::spawn({
        let budget = budget.clone();
        let timed_out = timed_out.clone();
        async move {
            let _run = run;
            loop {
                if budget.expired() {
                    timed_out.store(true, std::sync::atomic::Ordering::Relaxed);
                    break;
                }
                let forward = async {
                    match data.next().await {
                        Some(frame) => sender.send(frame).await.map(|_| true).unwrap_or(false),
                        None => false,
                    }
                };
                match tokio::time::timeout_at(budget.deadline, forward).await {
                    Ok(true) => {}
                    Ok(false) => break,
                    Err(_) => {
                        timed_out.store(true, std::sync::atomic::Ordering::Relaxed);
                        break;
                    }
                }
            }
            // Dropping the body releases the CallGuard, Adapter stream/process, lane and active task.
        }
    });
    let task = StreamTask(task);
    let stream = async_stream::stream! {
        let _task = task;
        let mut terminal_sent = false;
        while let Some(frame) = receiver.recv().await {
            if budget.expired() {
                if !terminal_sent {
                    yield Ok(failure_frame(&budget, responses, budget.overall_timeout_error(), true));
                }
                return;
            }
            if let Ok(bytes) = &frame {
                terminal_sent |= terminal_frame(bytes, responses);
            }
            yield frame;
        }
        if !terminal_sent && timed_out.load(std::sync::atomic::Ordering::Relaxed) {
            yield Ok(failure_frame(&budget, responses, budget.overall_timeout_error(), true));
        }
    };
    Response::from_parts(parts, Body::from_stream(stream))
}
struct StreamTask(tokio::task::JoinHandle<()>);
impl Drop for StreamTask {
    fn drop(&mut self) {
        self.0.abort();
    }
}
fn terminal_frame(frame: &[u8], responses: bool) -> bool {
    if responses {
        [
            b"event: response.completed\n".as_slice(),
            b"event: response.incomplete\n",
            b"event: response.failed\n",
        ]
        .iter()
        .any(|prefix| frame.starts_with(prefix))
    } else {
        frame.starts_with(b"data: [DONE]\n") || frame.starts_with(b"data: {\"error\":")
    }
}

pub(crate) fn failure_frame(
    budget: &ExecutionBudget,
    responses: bool,
    mut error: serde_json::Value,
    done: bool,
) -> axum::body::Bytes {
    budget.annotate_failure(&mut error);
    let frame = if responses {
        let value = serde_json::json!({"type":"response.failed","sequence_number":budget.next_sequence(),"response":{"id":budget.response_id.lock().unwrap().clone(),"object":"response","status":"failed","output":[],"error":error}});
        format!("event: response.failed\ndata: {}\n\n", value)
    } else {
        format!(
            "data: {}\n\n{}",
            serde_json::json!({"error":error}),
            if done { "data: [DONE]\n\n" } else { "" }
        )
    };
    frame.into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use localmux_adapter_sdk::{
        Adapter, AdapterError, NormalizedRequest, NormalizedResponse, NormalizedStream,
    };
    use localmux_domain::{AdapterKind, HealthStatus, ModelDescriptor};
    use std::time::Duration;
    struct Agent;
    #[async_trait]
    impl Adapter for Agent {
        fn id(&self) -> &'static str {
            "synthetic"
        }
        fn kind(&self) -> AdapterKind {
            AdapterKind::Agent
        }
        async fn health(&self) -> HealthStatus {
            HealthStatus::Healthy
        }
        async fn list_models(&self) -> Result<Vec<ModelDescriptor>, AdapterError> {
            Ok(vec![])
        }
        async fn invoke(&self, _: NormalizedRequest) -> Result<NormalizedResponse, AdapterError> {
            Err(AdapterError::ProcessFailed)
        }
        async fn invoke_stream(
            &self,
            _: NormalizedRequest,
        ) -> Result<NormalizedStream, AdapterError> {
            Err(AdapterError::ProcessFailed)
        }
    }
    #[tokio::test]
    async fn queue_interval_and_execution_share_the_admission_deadline() {
        let state = super::super::GatewayState::new(localmux_storage::open_memory().await.unwrap());
        tokio::time::pause();
        let initial = ExecutionBudget::default();
        let mut permit = state.acquire_agent(&Agent, &initial).await.unwrap();
        super::super::mark_dispatch(&mut permit);
        let budget = ExecutionBudget::default();
        let pending = tokio::spawn({
            let state = state.clone();
            let budget = budget.clone();
            async move { state.acquire_agent(&Agent, &budget).await }
        });
        tokio::task::yield_now().await;
        tokio::time::advance(Duration::from_secs(25)).await;
        drop(permit);
        let mut permit = pending.await.unwrap().unwrap();
        super::super::mark_dispatch(&mut permit);
        let timer = budget.measure(Phase::Adapter);
        tokio::time::sleep(Duration::from_secs(10)).await;
        drop(timer);
        let measured = budget.snapshot();
        assert_eq!(measured.queue_wait_ms, Some(25_000));
        assert!(measured.interval_wait_ms.unwrap() <= 1);
        assert!((10_000..=10_005).contains(&measured.adapter_ms.unwrap()));
        assert_eq!(measured.model_execution_ms, None);
        assert_eq!(
            measured.upstream_cancel_verified.as_deref(),
            Some("UNKNOWN")
        );
        assert!((35_000..=35_005).contains(&budget.accepted.elapsed().as_millis()));
        assert!(
            budget.deadline - tokio::time::Instant::now()
                <= super::super::REQUEST_TIMEOUT - Duration::from_secs(35)
        );
        drop(permit);
        let mut permit = state
            .acquire_agent(&Agent, &ExecutionBudget::default())
            .await
            .unwrap();
        super::super::mark_dispatch(&mut permit);
        drop(permit);
        let expired_interval = ExecutionBudget {
            deadline: tokio::time::Instant::now() + Duration::from_secs(1),
            ..Default::default()
        };
        let error = state
            .acquire_agent(&Agent, &expired_interval)
            .await
            .unwrap_err();
        assert_eq!(error.status(), axum::http::StatusCode::GATEWAY_TIMEOUT);
        tokio::time::advance(Duration::from_secs(5)).await;
        assert!(state
            .acquire_agent(&Agent, &ExecutionBudget::default())
            .await
            .is_ok());
    }
    #[tokio::test]
    async fn queue_deadline_precedes_start_and_does_not_leak_a_lane() {
        let state = super::super::GatewayState::new(localmux_storage::open_memory().await.unwrap());
        tokio::time::pause();
        let permit = state
            .acquire_agent(&Agent, &ExecutionBudget::default())
            .await
            .unwrap();
        let error = state
            .acquire_agent(&Agent, &ExecutionBudget::default())
            .await
            .unwrap_err();
        assert_eq!(error.status(), axum::http::StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(error.headers()["Retry-After"], "5");
        let budget = ExecutionBudget {
            deadline: tokio::time::Instant::now() + Duration::from_secs(2),
            ..Default::default()
        };
        let error = state.acquire_agent(&Agent, &budget).await.unwrap_err();
        assert_eq!(error.status(), axum::http::StatusCode::GATEWAY_TIMEOUT);
        drop(permit);
        assert!(state
            .acquire_agent(&Agent, &ExecutionBudget::default())
            .await
            .is_ok());
    }
    #[tokio::test]
    async fn an_unconsumed_sse_body_expires_and_releases_the_lane_without_being_polled() {
        use axum::{routing::post, Router};
        use http_body_util::BodyExt;
        use tower::ServiceExt;
        let state = super::super::GatewayState::new(localmux_storage::open_memory().await.unwrap());
        let app = Router::new().route("/v1/chat/completions", post(|axum::extract::State(state): axum::extract::State<super::super::GatewayState>, axum::extract::Extension(budget): axum::extract::Extension<ExecutionBudget>| async move {
            let permit = state.acquire_agent(&Agent, &budget).await.unwrap();
            let body = async_stream::stream! {
                let _permit = permit;
                yield Ok::<_, std::io::Error>(axum::body::Bytes::from_static(b"data: premature-success\n\n"));
                std::future::pending::<()>().await;
            };
            Response::builder().header("content-type", "text/event-stream").body(Body::from_stream(body)).unwrap()
        })).layer(axum::middleware::from_fn_with_state(state.clone(), admit)).with_state(state.clone());
        tokio::time::pause();
        let response = app
            .oneshot(
                axum::http::Request::builder()
                    .method("POST")
                    .uri("/v1/chat/completions")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        tokio::task::yield_now().await;
        assert_eq!(state.active_tasks(), 1);
        tokio::time::advance(super::super::REQUEST_TIMEOUT + Duration::from_secs(1)).await;
        tokio::task::yield_now().await;
        assert_eq!(state.active_tasks(), 0);
        let lane = state
            .agent_lanes
            .lock()
            .await
            .get("synthetic")
            .unwrap()
            .clone();
        assert!(lane.try_lock().is_ok());
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        let text = std::str::from_utf8(&bytes).unwrap();
        assert!(text.contains("LMX_PROCESS_TIMEOUT"));
        assert!(!text.contains("premature-success"));
    }
}
