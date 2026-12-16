use super::*;

pub(crate) const ALIASES: [&str; 4] = ["free", "cheap", "balanced", "best"];

#[derive(Clone)]
pub(crate) struct Target {
    pub connection: Connection,
    pub descriptor: ModelDescriptor,
    pub observed_at: i64,
    pub candidate: RouteCandidate,
}

fn allowed(key: Option<&localmux_storage::ApiKeyRecord>, requested: &str, target: &Target) -> bool {
    key.is_none_or(|key| {
        target_allowed(
            key,
            requested,
            &target.descriptor.id,
            target.connection.as_ref(),
        )
    })
}

impl GatewayState {
    pub(crate) async fn connection_targets(&self, connection: Connection) -> Vec<Target> {
        let health = connection.health().await;
        if !matches!(health, HealthStatus::Healthy | HealthStatus::Degraded)
            || !self.is_current(&connection).await
        {
            return Vec::new();
        }

        let mut cache = connection.catalog.lock().await;
        if cache
            .as_ref()
            .is_none_or(|observation| !observation.is_fresh())
        {
            if !self.is_current(&connection).await {
                return Vec::new();
            }
            let models = connection.list_models().await.ok();
            *cache = Some(CatalogObservation::new(models));
        }
        let Some(CatalogObservation {
            models: Some(models),
            observed_at,
            ..
        }) = cache.as_ref()
        else {
            return Vec::new();
        };
        let observed_at = *observed_at;
        let models = models.clone();
        drop(cache);
        if !self.is_current(&connection).await {
            return Vec::new();
        }
        let reserve_available = self
            .quotas
            .get(connection.id())
            .is_some_and(|snapshot| snapshot.fresh_confirmed_available(now(), 600));
        models
            .into_iter()
            .filter(|model| {
                model
                    .id
                    .split_once('/')
                    .is_some_and(|(prefix, _)| prefix == connection.id())
            })
            .map(|mut descriptor| {
                descriptor.chat.expire_evidence(now());
                Target {
                    candidate: RouteCandidate {
                        model_id: descriptor.id.clone(),
                        connection_id: connection.id().into(),
                        cost_mode: descriptor.cost_mode.clone(),
                        quota_multiplier: None,
                        reserve_available,
                        health: health.clone(),
                    },
                    connection: connection.clone(),
                    descriptor,
                    observed_at,
                }
            })
            .collect()
    }

    pub(crate) async fn catalog_targets(
        &self,
        key: Option<&localmux_storage::ApiKeyRecord>,
    ) -> Vec<Target> {
        let adapters = self.adapters.read().await.clone();
        let mut targets: Vec<_> = futures_util::future::join_all(
            adapters
                .into_iter()
                .filter(|connection| {
                    key.is_none_or(|key| {
                        key.policy
                            .permits_connection(connection.id(), connection.kind())
                            && (connection.kind() != AdapterKind::Agent
                                || key.scopes.iter().any(|scope| scope == "agent:invoke"))
                    })
                })
                .map(|connection| self.connection_targets(connection)),
        )
        .await
        .into_iter()
        .flatten()
        .collect();
        let adapters = self.adapters.read().await;
        targets.retain(|target| contains_instance(&adapters, &target.connection));
        targets
    }

    pub(crate) fn select_target<'a>(
        &self,
        requested: &str,
        targets: &'a [Target],
        key: Option<&localmux_storage::ApiKeyRecord>,
        policy: &RoutePolicy,
    ) -> Result<&'a Target, RouteError> {
        let candidate = localmux_router::select_from(
            requested,
            targets
                .iter()
                .filter(|target| allowed(key, requested, target))
                .map(|target| &target.candidate),
            policy,
            &self.breaker,
            Instant::now(),
        )?;
        Ok(targets
            .iter()
            .find(|target| std::ptr::eq(&target.candidate, candidate))
            .expect("selected candidate is from targets"))
    }

    pub(crate) async fn resolve_target(
        &self,
        key: &localmux_storage::ApiKeyRecord,
        requested: &str,
        sticky: Option<(&str, &str)>,
    ) -> Result<Target, Box<Response>> {
        let policy = self.route_policy().await;
        let fixed = if requested == "best" {
            policy
                .best_model
                .as_deref()
                .ok_or_else(|| Box::new(route_error(RouteError::NoEligibleRoute)))?
        } else {
            requested
        };
        let exact = sticky.or_else(|| {
            fixed
                .split_once('/')
                .map(|(connection, _)| (connection, fixed))
        });
        let targets = if let Some((connection_id, model)) = exact {
            let Some(connection) = self.connection(connection_id).await else {
                return Err(Box::new(route_error(RouteError::ModelUnavailable)));
            };
            if !target_allowed(key, requested, model, connection.as_ref()) {
                return Err(permission_denied());
            }
            if let Some(response) = connection_cooldown(self, connection_id) {
                return Err(Box::new(response));
            }
            let mut targets = self.connection_targets(connection).await;
            targets.retain(|target| target.descriptor.id == model);
            targets
        } else if ALIASES.contains(&requested) {
            self.catalog_targets(Some(key)).await
        } else {
            return Err(Box::new(route_error(RouteError::ModelUnavailable)));
        };

        match self.select_target(requested, &targets, Some(key), &policy) {
            Ok(target) => Ok(target.clone()),
            Err(_)
                if exact.is_none()
                    && self
                        .select_target(requested, &targets, None, &policy)
                        .is_ok() =>
            {
                Err(permission_denied())
            }
            Err(kind) => Err(Box::new(route_error(kind))),
        }
    }

    pub(crate) async fn confirm_dispatch(
        &self,
        admitted_key: &localmux_storage::ApiKeyRecord,
        scope: &str,
        requested: &str,
        target: &Target,
        budget: &execution::ExecutionBudget,
    ) -> Result<(), Box<Response>> {
        if ALIASES.contains(&requested) {
            let policy = self.route_policy().await;
            let mut check = target.clone();
            check.candidate.reserve_available = self
                .quotas
                .get(target.connection.id())
                .is_some_and(|snapshot| snapshot.fresh_confirmed_available(now(), 600));
            self.select_target(requested, &[check], None, &policy)
                .map_err(|kind| {
                    Box::new(
                        connection_cooldown(self, target.connection.id())
                            .unwrap_or_else(|| route_error(kind)),
                    )
                })?;
        }

        let current = localmux_storage::active_api_key_by_id(&self.pool, &admitted_key.id)
            .await
            .map_err(|_| {
                Box::new(error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "LMX_INTERNAL_ERROR",
                    "Credential lookup failed",
                ))
            })?;
        if !current.is_some_and(|current| {
            current.policy.valid()
                && current.scopes.iter().any(|item| item == scope)
                && allowed(Some(&current), requested, target)
        }) {
            return Err(permission_denied());
        }
        self.ensure_current(&target.connection).await?;
        if budget.expired() {
            return Err(Box::new(budget.timeout_response()));
        }
        if let Some(response) = connection_cooldown(self, target.connection.id()) {
            return Err(Box::new(response));
        }
        Ok(())
    }
}
