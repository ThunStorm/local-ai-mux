use localmux_gateway::{serve, GatewayState};
use sha2::{Digest, Sha256};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let key = std::env::var("LOCALMUX_TEST_API_KEY")?;
    if !key.starts_with("lmx_test_") {
        anyhow::bail!("Only synthetic test keys are accepted");
    }
    let port: u16 = std::env::var("LOCALMUX_TEST_PORT")?.parse()?;
    anyhow::ensure!(
        port >= 1024 && port != localmux_gateway::DEFAULT_PORT,
        "Use an isolated synthetic test port"
    );
    let downstream = std::env::var("LOCALMUX_DOWNSTREAM_SMOKE").as_deref() == Ok("1");
    let pool = localmux_storage::open_memory().await?;
    let hash = format!("{:x}", Sha256::digest(key.as_bytes()));
    localmux_storage::insert_api_key(
        &pool,
        "compat",
        &hash,
        &[
            "models:read".into(),
            "chat:invoke".into(),
            "responses:invoke".into(),
        ],
    )
    .await?;
    if downstream {
        let revoked_key = format!("{key}_revoked");
        let revoked_hash = format!("{:x}", Sha256::digest(revoked_key.as_bytes()));
        localmux_storage::insert_api_key(
            &pool,
            "revoked-fixture",
            &revoked_hash,
            &["chat:invoke".into()],
        )
        .await?;
        localmux_storage::revoke_api_key(&pool, "revoked-fixture").await?;
        sqlx::query(
            "CREATE TRIGGER refuse_fixture_finish BEFORE UPDATE ON call_records
            WHEN OLD.requested_model='fixture/persist-fail' AND NEW.status='completed'
            BEGIN SELECT RAISE(ABORT, 'synthetic persistence failure'); END",
        )
        .execute(&pool)
        .await?;
    }
    let state = GatewayState::mock(pool);
    state
        .register(std::sync::Arc::new(ReliabilityFixture {
            id: "fixture",
            downstream,
        }))
        .await;
    if downstream {
        state
            .register(std::sync::Arc::new(ReliabilityFixture {
                id: "timeout-fixture",
                downstream,
            }))
            .await;
    }
    serve(state, port).await?;
    Ok(())
}

// Only compiled in the synthetic harness; never registered by the desktop app.
struct ReliabilityFixture {
    id: &'static str,
    downstream: bool,
}
#[async_trait::async_trait]
impl localmux_adapter_sdk::Adapter for ReliabilityFixture {
    fn id(&self) -> &'static str {
        self.id
    }
    fn kind(&self) -> localmux_domain::AdapterKind {
        localmux_domain::AdapterKind::Mock
    }
    async fn health(&self) -> localmux_domain::HealthStatus {
        localmux_domain::HealthStatus::Healthy
    }
    async fn list_models(
        &self,
    ) -> Result<Vec<localmux_domain::ModelDescriptor>, localmux_adapter_sdk::AdapterError> {
        let names = match (self.id, self.downstream) {
            ("timeout-fixture", _) => &["one"][..],
            (_, true) => &[
                "length",
                "cancel",
                "wait",
                "error",
                "extract",
                "persist-fail",
            ],
            (_, false) => &["length", "cancel", "wait", "error"],
        };
        Ok(names
            .iter()
            .map(|name| localmux_domain::ModelDescriptor {
                id: format!("{}/{name}", self.id),
                provider_id: self.id.into(),
                connection_id: None,
                cost_mode: localmux_domain::CostMode::Unknown,
                supports_streaming: true,
                supports_session: false,
                chat: localmux_domain::ChatCapabilities::http_text(),
            })
            .collect())
    }
    async fn invoke(
        &self,
        request: localmux_adapter_sdk::NormalizedRequest,
    ) -> Result<localmux_adapter_sdk::NormalizedResponse, localmux_adapter_sdk::AdapterError> {
        if request.model == "fixture/error" {
            return Err(localmux_adapter_sdk::AdapterError::RateLimited);
        }
        if request.model == "fixture/wait" {
            std::future::pending::<()>().await;
        }
        if self.id == "timeout-fixture" {
            return Err(localmux_adapter_sdk::AdapterError::TimeoutAt {
                layer: localmux_adapter_sdk::TimeoutLayer::ProviderHttp,
                limit: std::time::Duration::from_secs(120),
            });
        }
        let text = if request.model == "fixture/extract" {
            r#"{"places":[{"name":"Synthetic Market","evidence_ids":["segment-1"]}]}"#
        } else {
            "fixture-text"
        };
        Ok(localmux_adapter_sdk::NormalizedResponse {
            text: text.into(),
            provider_session_id: None,
            metadata: fixture_metadata(&request.model),
        })
    }
    async fn invoke_session_events(
        &self,
        request: localmux_adapter_sdk::NormalizedRequest,
        session: Option<&str>,
    ) -> Result<localmux_adapter_sdk::SessionEventStream, localmux_adapter_sdk::AdapterError> {
        if session.is_some() {
            return Err(localmux_adapter_sdk::AdapterError::Unsupported);
        }
        Ok(localmux_adapter_sdk::SessionEventStream {
            stream: self.invoke_events(request).await?,
            provider_session_id: Default::default(),
        })
    }
    async fn invoke_events(
        &self,
        request: localmux_adapter_sdk::NormalizedRequest,
    ) -> Result<localmux_adapter_sdk::EventStream, localmux_adapter_sdk::AdapterError> {
        use localmux_adapter_sdk::StreamEvent;
        if request.model == "fixture/error" {
            return Err(localmux_adapter_sdk::AdapterError::RateLimited);
        }
        Ok(Box::pin(async_stream::stream! {
            yield Ok(StreamEvent::Delta("fixture-text".into()));
            if request.model == "fixture/wait" { std::future::pending::<()>().await; }
            yield Ok(StreamEvent::Completed(fixture_metadata(&request.model)));
        }))
    }
}
fn fixture_metadata(model: &str) -> localmux_adapter_sdk::ResponseMetadata {
    use localmux_adapter_sdk::{FinishReason, ResponseMetadata, TokenUsage};
    ResponseMetadata {
        finish_reason: match model {
            "fixture/cancel" => FinishReason::Cancelled,
            "fixture/extract" | "fixture/persist-fail" => FinishReason::Stop,
            _ => FinishReason::Length,
        },
        finish_source: Some("provider_reported".into()),
        actual_model: Some("synthetic-upstream".into()),
        actual_model_source: Some("provider_reported".into()),
        usage: Some(TokenUsage {
            input_tokens: Some(2),
            output_tokens: Some(3),
            total_tokens: Some(5),
            cached_input_tokens: Some(1),
            source: "provider_reported".into(),
            scope: "request".into(),
            ..Default::default()
        }),
        ..Default::default()
    }
}
