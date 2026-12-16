use async_trait::async_trait;
use axum::{body::Body, http::Request, response::Response};
use localmux_adapter_sdk::{Adapter, AdapterError, NormalizedRequest, NormalizedResponse};
use localmux_domain::{AdapterKind, ChatCapabilities, CostMode, HealthStatus, ModelDescriptor};
use localmux_gateway::{router, GatewayState};
use localmux_quota::{QuotaBucket, QuotaSource};
use serde_json::{json, Value};
use std::{
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    time::Duration,
};
use tokio::sync::Notify;
use tower::ServiceExt;

#[derive(Default)]
struct Gate {
    reached: Notify,
    resume: Notify,
}
impl Gate {
    async fn block(&self) {
        self.reached.notify_one();
        self.resume.notified().await;
    }
    async fn wait(&self) {
        tokio::time::timeout(Duration::from_secs(3), self.reached.notified())
            .await
            .expect("fixture did not reach barrier");
    }
}

struct Probe {
    id: &'static str,
    model: &'static str,
    kind: AdapterKind,
    cost_mode: CostMode,
    session: bool,
    quota_gate: Option<Arc<Gate>>,
    buckets: std::sync::Mutex<Vec<QuotaBucket>>,
    error_after_invocation: bool,
    health_seen: Notify,
    health_gate: Option<Arc<Gate>>,
    catalog_gate: Option<Arc<Gate>>,
    invocation_gate: Option<Arc<Gate>>,
    calls: AtomicUsize,
    catalogs: AtomicUsize,
}
impl Probe {
    fn new(id: &'static str, model: &'static str) -> Self {
        Self {
            id,
            model,
            kind: AdapterKind::Provider,
            cost_mode: CostMode::Free,
            session: false,
            quota_gate: None,
            buckets: Default::default(),
            error_after_invocation: false,
            health_seen: Notify::new(),
            health_gate: None,
            catalog_gate: None,
            invocation_gate: None,
            calls: Default::default(),
            catalogs: Default::default(),
        }
    }
}
#[async_trait]
impl Adapter for Probe {
    fn id(&self) -> &'static str {
        self.id
    }
    fn kind(&self) -> AdapterKind {
        self.kind.clone()
    }
    async fn health(&self) -> HealthStatus {
        self.health_seen.notify_one();
        if let Some(gate) = &self.health_gate {
            gate.block().await;
        }
        HealthStatus::Healthy
    }
    async fn list_models(&self) -> Result<Vec<ModelDescriptor>, AdapterError> {
        if self.catalogs.fetch_add(1, Ordering::Relaxed) == 0 {
            if let Some(gate) = &self.catalog_gate {
                gate.block().await;
            }
        }
        Ok(vec![ModelDescriptor {
            id: self.model.into(),
            provider_id: self.id.into(),
            connection_id: None,
            cost_mode: self.cost_mode.clone(),
            supports_streaming: true,
            supports_session: self.session,
            chat: ChatCapabilities::http_text(),
        }])
    }
    async fn get_quotas(&self) -> Result<Vec<QuotaBucket>, AdapterError> {
        if let Some(gate) = &self.quota_gate {
            gate.block().await;
        }
        Ok(self.buckets.lock().unwrap().clone())
    }
    async fn resume(
        &self,
        request: NormalizedRequest,
        session: &str,
    ) -> Result<NormalizedResponse, AdapterError> {
        assert!(self.session);
        assert_eq!(session, "native-session");
        self.invoke(request).await
    }
    async fn invoke(&self, _: NormalizedRequest) -> Result<NormalizedResponse, AdapterError> {
        if self.calls.fetch_add(1, Ordering::Relaxed) == 0 {
            if let Some(gate) = &self.invocation_gate {
                gate.block().await;
            }
        }
        if self.error_after_invocation {
            return Err(AdapterError::RateLimited);
        }
        Ok(NormalizedResponse {
            text: self.model.into(),
            provider_session_id: self.session.then(|| "native-session".to_owned()),
            metadata: Default::default(),
        })
    }
}

async fn setup() -> (GatewayState, String) {
    let state = GatewayState::new(localmux_storage::open_memory().await.unwrap());
    let (_, key) = state
        .create_key(&["models:read", "chat:invoke", "responses:invoke"])
        .await
        .unwrap();
    (state, key)
}

async fn get(state: GatewayState, key: &str, path: &str) -> Value {
    let response = router(state)
        .oneshot(
            Request::get(path)
                .header("authorization", format!("Bearer {key}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    let buf = axum::body::to_bytes(response.into_body(), 64 * 1024)
        .await
        .unwrap();
    serde_json::from_slice(&buf).unwrap()
}

async fn post(state: GatewayState, key: &str, path: &str, model: &str) -> Response {
    let body = if path == "/v1/responses" {
        json!({"model":model,"input":"fixture"})
    } else {
        json!({"model":model,"messages":[{"role":"user","content":"fixture"}]})
    };
    post_body(state, key, path, body).await
}

async fn post_body(state: GatewayState, key: &str, path: &str, body: Value) -> Response {
    router(state)
        .oneshot(
            Request::post(path)
                .header("authorization", format!("Bearer {key}"))
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap()
}

#[tokio::test]
async fn old_health_result_cannot_populate_replacement_catalog() {
    let (state, key) = setup().await;
    let gate = Arc::new(Gate::default());
    state
        .register(Arc::new(Probe {
            health_gate: Some(gate.clone()),
            ..Probe::new("race", "race/old")
        }))
        .await;
    let pending = tokio::spawn({
        let state = state.clone();
        let key = key.clone();
        async move { get(state, &key, "/v1/models").await }
    });
    gate.wait().await;
    state.unregister("race").await;
    state
        .register(Arc::new(Probe::new("race", "race/new")))
        .await;
    gate.resume.notify_one();
    assert!(!pending.await.unwrap().to_string().contains("race/old"));
    for path in ["/v1/models", "/api/chat/models"] {
        let models = get(state.clone(), &key, path).await.to_string();
        assert!(!models.contains("race/old"), "{models}");
        assert!(models.contains("race/new"), "{models}");
    }
}

#[tokio::test]
async fn error_from_displaced_connection_cannot_cool_replacement() {
    for path in ["/v1/chat/completions", "/v1/responses"] {
        let (state, key) = setup().await;
        let gate = Arc::new(Gate::default());
        let old = Arc::new(Probe {
            invocation_gate: Some(gate.clone()),
            error_after_invocation: true,
            ..Probe::new("race", "race/model")
        });
        state.register(old.clone()).await;
        let pending = tokio::spawn({
            let state = state.clone();
            let key = key.clone();
            async move { post(state, &key, path, "race/model").await }
        });
        gate.wait().await;
        let replacement = Arc::new(Probe::new("race", "race/model"));
        state.register(replacement.clone()).await;
        assert_eq!(
            state.connection_runtime_status("race").await["state"],
            "IDLE"
        );
        gate.resume.notify_one();
        assert_eq!(pending.await.unwrap().status(), 429);
        assert_eq!(post(state, &key, path, "race/model").await.status(), 200);
        assert_eq!(old.calls.load(Ordering::Relaxed), 1);
        assert_eq!(replacement.calls.load(Ordering::Relaxed), 1);
    }
}

const APIS: [&str; 2] = ["/v1/chat/completions", "/v1/responses"];

#[tokio::test]
async fn directory_and_protocols_apply_permissions_before_alias_ranking() {
    let (state, _) = setup().await;
    let denied = Arc::new(Probe::new("a", "a/one"));
    let allowed = Arc::new(Probe::new("b", "b/one"));
    state.register(denied.clone()).await;
    state.register(allowed.clone()).await;
    state
        .set_route_policy(localmux_router::RoutePolicy {
            best_model: Some("a/one".into()),
            priority: vec!["a/one".into(), "b/one".into()],
            ..Default::default()
        })
        .await;
    let (_, key) = state
        .create_key_with_policy(
            &["models:read", "chat:invoke", "responses:invoke"],
            localmux_security::KeyRestrictions {
                allowed_connections: vec!["b".into()],
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let models = get(state.clone(), &key, "/v1/models").await;
    let ids: Vec<_> = models["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|model| model["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["b/one", "free", "cheap", "balanced"]);
    for path in APIS {
        for alias in ["free", "cheap", "balanced"] {
            assert_eq!(post(state.clone(), &key, path, alias).await.status(), 200);
        }
        assert_eq!(post(state.clone(), &key, path, "best").await.status(), 403);
        assert_eq!(
            post(state.clone(), &key, path, "b/unlisted").await.status(),
            404
        );
        assert_eq!(post(state.clone(), &key, path, "a/one").await.status(), 403);
    }
    assert_eq!(denied.calls.load(Ordering::Relaxed), 0);
    assert_eq!(allowed.calls.load(Ordering::Relaxed), 6);
}

#[tokio::test]
async fn nested_unmapped_fields_are_rejected_before_dispatch() {
    let (state, key) = setup().await;
    let provider = Arc::new(Probe::new("fixture", "fixture/one"));
    state.register(provider.clone()).await;
    let bad = [
        (
            APIS[0],
            json!({"model":"fixture/one","messages":[{"role":"user","content":"x","name":"discarded"}]}),
        ),
        (
            APIS[1],
            json!({"model":"fixture/one","input":[{"role":"user","type":"different","content":"x"}]}),
        ),
        (
            APIS[1],
            json!({"model":"fixture/one","input":[{"role":"user","content":[{"type":"input_text","text":"x","ignored":true}]}]}),
        ),
    ];
    for (path, body) in bad {
        assert_eq!(
            post_body(state.clone(), &key, path, body).await.status(),
            400
        );
    }
    assert_eq!(provider.calls.load(Ordering::Relaxed), 0);
    let valid = json!({"model":"fixture/one","input":[{"role":"user","type":"message","content":[{"type":"input_text","text":"x"}]}]});
    assert_eq!(post_body(state, &key, APIS[1], valid).await.status(), 200);
    assert_eq!(provider.calls.load(Ordering::Relaxed), 1);
}

enum Change {
    Revoke,
    Narrow,
    Replace,
}

async fn waiting_agent_request(path: &'static str, change: Change, expected: u16) {
    let (state, _) = setup().await;
    let gate = Arc::new(Gate::default());
    let adapter = Arc::new(Probe {
        kind: AdapterKind::Agent,
        invocation_gate: Some(gate.clone()),
        ..Probe::new("agent", "agent/one")
    });
    state.register(adapter.clone()).await;
    let scopes = ["chat:invoke", "responses:invoke", "agent:invoke"];
    let policy = localmux_security::KeyRestrictions {
        execution_profile: localmux_security::ExecutionProfile::ReadOnlyAgent,
        rate_limit_per_minute: 2,
        ..Default::default()
    };
    let (id, key) = state
        .create_key_with_policy(&scopes, policy.clone())
        .await
        .unwrap();
    let send = || {
        let state = state.clone();
        let key = key.clone();
        tokio::spawn(async move { post(state, &key, path, "agent/one").await.status() })
    };
    let first = send();
    gate.wait().await;
    adapter.health_seen.notified().await;
    let second = send();
    tokio::time::timeout(Duration::from_secs(3), adapter.health_seen.notified())
        .await
        .expect("queued request never resolved its model");
    match change {
        Change::Revoke => localmux_storage::revoke_api_key(&state.pool, &id)
            .await
            .unwrap(),
        Change::Narrow => localmux_storage::update_api_key_access(
            &state.pool,
            &id,
            &scopes.map(str::to_owned),
            &localmux_security::KeyRestrictions {
                allowed_connections: vec!["different".into()],
                ..policy
            },
        )
        .await
        .unwrap(),
        Change::Replace => {
            let replacement = Arc::new(Probe {
                kind: AdapterKind::Agent,
                ..Probe::new("agent", "agent/one")
            });
            state.register(replacement.clone()).await;
            assert_eq!(replacement.calls.load(Ordering::Relaxed), 0);
        }
    }
    gate.resume.notify_one();
    assert_eq!(first.await.unwrap(), 200);
    assert_eq!(second.await.unwrap(), expected);
    assert_eq!(adapter.calls.load(Ordering::Relaxed), 1);
}

#[tokio::test]
async fn waiting_agent_requests_revalidate_scope_policy_and_generation() {
    tokio::join!(
        waiting_agent_request(APIS[0], Change::Revoke, 403),
        waiting_agent_request(APIS[0], Change::Narrow, 403),
        waiting_agent_request(APIS[1], Change::Revoke, 403),
        waiting_agent_request(APIS[1], Change::Narrow, 403),
        waiting_agent_request(APIS[0], Change::Replace, 503),
        waiting_agent_request(APIS[1], Change::Replace, 503),
    );
}

#[tokio::test]
async fn dispatch_confirmation_does_not_debit_rate_limit_twice() {
    for path in APIS {
        let (state, _) = setup().await;
        let provider = Arc::new(Probe::new("fixture", "fixture/one"));
        state.register(provider.clone()).await;
        let (_, key) = state
            .create_key_with_policy(
                &["chat:invoke", "responses:invoke"],
                localmux_security::KeyRestrictions {
                    rate_limit_per_minute: 2,
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        for expected in [200, 200, 429] {
            assert_eq!(
                post(state.clone(), &key, path, "fixture/one")
                    .await
                    .status(),
                expected
            );
        }
        assert_eq!(provider.calls.load(Ordering::Relaxed), 2);
    }
}

#[tokio::test]
async fn slow_catalog_coalesces_without_blocking_a_ready_exact_target() {
    let (state, key) = setup().await;
    let gate = Arc::new(Gate::default());
    let cold = Arc::new(Probe {
        catalog_gate: Some(gate.clone()),
        ..Probe::new("cold", "cold/one")
    });
    let warm = Arc::new(Probe::new("warm", "warm/one"));
    state.register(cold.clone()).await;
    state.register(warm.clone()).await;
    assert_eq!(
        post(state.clone(), &key, APIS[0], "warm/one")
            .await
            .status(),
        200
    );

    let mut pending = tokio::task::JoinSet::new();
    for i in 0..20 {
        let state = state.clone();
        let key = key.clone();
        pending.spawn(async move { post(state, &key, APIS[i % 2], "cold/one").await.status() });
    }
    gate.wait().await;
    for path in APIS {
        let result = tokio::time::timeout(
            Duration::from_secs(1),
            post(state.clone(), &key, path, "warm/one"),
        )
        .await
        .expect("ready target waited for a separate directory");
        assert_eq!(result.status(), 200);
    }
    assert_eq!(cold.catalogs.load(Ordering::Relaxed), 1);
    gate.resume.notify_one();
    while let Some(result) = pending.join_next().await {
        assert_eq!(result.unwrap(), 200);
    }
    assert_eq!(cold.catalogs.load(Ordering::Relaxed), 1);
    assert_eq!(cold.calls.load(Ordering::Relaxed), 20);
    assert_eq!(warm.catalogs.load(Ordering::Relaxed), 1);
}

fn quota_bucket(bucket_id: &str, remaining: f64, observed_at: i64) -> QuotaBucket {
    QuotaBucket {
        connection_id: "quota".into(),
        bucket_id: bucket_id.into(),
        label: bucket_id.into(),
        remaining: Some(remaining),
        limit: Some(100.0),
        unit: None,
        reset_at: Some(observed_at + 3600),
        source: QuotaSource::ProviderReported,
        observed_at,
    }
}

#[tokio::test]
async fn quota_uses_current_instance_and_all_confirmed_windows() {
    let (state, key) = setup().await;
    let gate = Arc::new(Gate::default());
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let old = Arc::new(Probe {
        quota_gate: Some(gate.clone()),
        buckets: std::sync::Mutex::new(vec![quota_bucket("day", 100.0, now)]),
        cost_mode: CostMode::Reserve,
        ..Probe::new("quota", "quota/one")
    });
    state
        .set_route_policy(localmux_router::RoutePolicy {
            reserve_as_free: true,
            ..Default::default()
        })
        .await;
    state.register(old).await;
    localmux_storage::save_quota_buckets(&state.pool, "quota", &[quota_bucket("day", 99.0, now)])
        .await
        .unwrap();
    assert!(state.quota_buckets().await.is_empty());
    let pending = tokio::spawn({
        let state = state.clone();
        async move { state.refresh_quota_for("quota", true).await }
    });
    gate.wait().await;
    let new = Arc::new(Probe {
        buckets: std::sync::Mutex::new(vec![quota_bucket("day", 20.0, now + 3600)]),
        cost_mode: CostMode::Reserve,
        ..Probe::new("quota", "quota/one")
    });
    state.register(new.clone()).await;
    state.refresh_quota_for("quota", true).await;
    assert!(state.quota_buckets().await.is_empty());

    *new.buckets.lock().unwrap() = vec![
        quota_bucket("day", 20.0, now),
        quota_bucket("hour", 0.0, now),
    ];
    state.refresh_quota_for("quota", true).await;
    gate.resume.notify_one();
    pending.await.unwrap();
    assert_eq!(state.quota_buckets().await[0].remaining, Some(20.0));
    assert_eq!(state.quota_buckets().await.len(), 2);
    assert_eq!(
        localmux_storage::load_quota_buckets(&state.pool)
            .await
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        post(state.clone(), &key, APIS[0], "free").await.status(),
        429
    );

    *new.buckets.lock().unwrap() = vec![
        quota_bucket("day", 20.0, now),
        quota_bucket("hour", 10.0, now),
    ];
    state.refresh_quota_for("quota", true).await;
    assert_eq!(
        post(state.clone(), &key, APIS[1], "free").await.status(),
        200
    );
    new.buckets.lock().unwrap().clear();
    state.refresh_quota_for("quota", true).await;
    assert_eq!(state.quota_buckets().await[1].observed_at, now);

    state.register(new).await;
    assert!(state.quota_buckets().await.is_empty());
    assert_eq!(post(state, &key, APIS[0], "free").await.status(), 429);
}

#[tokio::test]
async fn responses_resume_requires_a_binding_to_the_same_registration() {
    let (state, key) = setup().await;
    let adapter = Arc::new(Probe {
        session: true,
        ..Probe::new("session", "session/one")
    });
    state.register(adapter.clone()).await;
    let first = post(state.clone(), &key, APIS[1], "session/one").await;
    assert_eq!(first.status(), 200);
    let bytes = axum::body::to_bytes(first.into_body(), 64 * 1024)
        .await
        .unwrap();
    let first: Value = serde_json::from_slice(&bytes).unwrap();
    let request = json!({"model":"session/one","input":"next","previous_response_id":first["id"]});
    let second = post_body(state.clone(), &key, APIS[1], request).await;
    assert_eq!(second.status(), 200);
    let bytes = axum::body::to_bytes(second.into_body(), 64 * 1024)
        .await
        .unwrap();
    let second: Value = serde_json::from_slice(&bytes).unwrap();
    let request =
        json!({"model":"session/one","input":"new generation","previous_response_id":second["id"]});

    state.register(adapter.clone()).await;
    assert_eq!(
        post_body(state.clone(), &key, APIS[1], request.clone())
            .await
            .status(),
        409
    );
    let restarted = GatewayState::new(state.pool.clone());
    restarted.register(adapter.clone()).await;
    assert_eq!(
        post_body(restarted, &key, APIS[1], request).await.status(),
        409
    );
    assert_eq!(adapter.calls.load(Ordering::Relaxed), 2);
}
