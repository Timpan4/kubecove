use super::session_scope::SessionScope;
use crate::commands::cluster_access::forwarded_bearer_token_digest;
use crate::models::{AppError, AppErrorKind};
use http::{HeaderValue, header::AUTHORIZATION};
use kube::client::Body;
use std::{
    future::Future,
    io,
    pin::Pin,
    sync::{
        Arc, RwLock,
        atomic::{AtomicBool, Ordering},
    },
};
use tower::{BoxError, Layer, Service};

// The server's OIDC mode can send each Kubernetes request as the signed-in
// user instead of with the kubeconfig's credentials (ADR 0022 amendment).
// Each session scope owns a slot holding its user's bearer token, and every
// client built in that scope reads the slot per request: a refreshed token
// applies to cached clients and watch reconnects without rebuilding them.
static ENABLED: AtomicBool = AtomicBool::new(false);

/// Turns forwarding on for the rest of the process. Kubeconfig credentials
/// are then never sent, and a client can only be built inside a session
/// scope.
pub fn enable_forwarded_bearer() {
    ENABLED.store(true, Ordering::SeqCst);
}

pub(crate) fn forwarded_bearer_enabled() -> bool {
    ENABLED.load(Ordering::SeqCst)
}

/// Retries inside kube-client would bypass the session check on the next attempt.
pub(crate) fn configure_forwarding(config: &mut kube::Config) {
    config.auth_info = kube::config::AuthInfo::default();
    config.default_retry = false;
}

#[derive(Default)]
pub(crate) struct BearerSlot(RwLock<BearerState>);

#[derive(Default)]
enum BearerState {
    #[default]
    Empty,
    Active(HeaderValue, u64),
    Closed,
}

impl BearerSlot {
    pub(crate) fn set(&self, token: Option<(&str, u64)>) {
        let mut slot = self.0.write().expect("forwarded bearer lock");
        if matches!(*slot, BearerState::Closed) {
            return;
        }
        let next = token.and_then(|(token, expires_unix)| {
            // HTTP Bearer credentials allow trailing padding only.
            let unpadded = token.trim_end_matches('=');
            if unpadded.is_empty()
                || !unpadded
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-._~+/".contains(&b))
            {
                return None;
            }
            let mut value = HeaderValue::from_str(&format!("Bearer {token}")).ok()?;
            value.set_sensitive(true);
            Some(BearerState::Active(value, expires_unix))
        });
        *slot = next.unwrap_or_default();
    }

    pub(crate) fn close(&self) {
        *self.0.write().expect("forwarded bearer lock") = BearerState::Closed;
    }

    pub(crate) fn get(&self) -> Option<HeaderValue> {
        let mut slot = self.0.write().expect("forwarded bearer lock");
        let BearerState::Active(value, expires) = &*slot else {
            return None;
        };
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        if now.is_ok_and(|now| now.as_secs() < *expires) {
            return Some(value.clone());
        }
        *slot = BearerState::Empty;
        None
    }
}

/// The layer for a client built now: the current scope's slot when
/// forwarding, and a pass-through otherwise.
pub(crate) fn forwarded_bearer_layer() -> Result<ForwardedBearerLayer, AppError> {
    layer_for(forwarded_bearer_enabled())
}

fn layer_for(enabled: bool) -> Result<ForwardedBearerLayer, AppError> {
    if !enabled {
        return Ok(ForwardedBearerLayer::passthrough());
    }
    // Without a scope there is no user to act as. The kubeconfig's own
    // credentials are already stripped, so refuse instead of going anonymous.
    let scope = SessionScope::current().ok_or_else(|| {
        AppError::new(
            "Kubernetes request outside a signed-in session",
            AppErrorKind::Forbidden,
        )
    })?;
    Ok(ForwardedBearerLayer::session(scope.bearer_slot()))
}

#[derive(Clone)]
pub(crate) struct ForwardedBearerLayer(Option<BearerBinding>);

#[derive(Clone)]
struct BearerBinding {
    slot: Arc<BearerSlot>,
    reviewed: Option<ReviewedPrincipal>,
}

#[derive(Clone)]
struct ReviewedPrincipal {
    credential_namespace: Option<String>,
    expected_principal: [u8; 32],
}

impl ForwardedBearerLayer {
    fn session(slot: Arc<BearerSlot>) -> Self {
        Self(Some(BearerBinding {
            slot,
            reviewed: None,
        }))
    }

    pub(crate) fn passthrough() -> Self {
        Self(None)
    }

    pub(crate) fn bound(
        slot: Arc<BearerSlot>,
        credential_namespace: Option<String>,
        expected_principal: [u8; 32],
    ) -> Self {
        Self(Some(BearerBinding {
            slot,
            reviewed: Some(ReviewedPrincipal {
                credential_namespace,
                expected_principal,
            }),
        }))
    }
}

impl<S> Layer<S> for ForwardedBearerLayer {
    type Service = ForwardedBearerService<S>;

    fn layer(&self, inner: S) -> Self::Service {
        ForwardedBearerService {
            inner,
            binding: self.0.clone(),
        }
    }
}

#[derive(Clone)]
pub(crate) struct ForwardedBearerService<S> {
    inner: S,
    binding: Option<BearerBinding>,
}

impl<S, B> Service<http::Request<Body>> for ForwardedBearerService<S>
where
    S: Service<http::Request<Body>, Response = http::Response<B>> + Send + 'static,
    S::Future: Send + 'static,
    S::Error: Into<BoxError>,
    B: Send + 'static,
{
    type Response = http::Response<B>;
    type Error = BoxError;
    type Future = Pin<Box<dyn Future<Output = Result<Self::Response, Self::Error>> + Send>>;

    fn poll_ready(
        &mut self,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Result<(), Self::Error>> {
        self.inner.poll_ready(cx).map_err(Into::into)
    }

    fn call(&mut self, mut request: http::Request<Body>) -> Self::Future {
        if let Some(binding) = &self.binding {
            let Some(value) = binding.slot.get() else {
                return Box::pin(async {
                    Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "forwarded Kubernetes credential is missing or expired",
                    )
                    .into())
                });
            };
            if let Some(reviewed) = &binding.reviewed
                && !value.to_str().is_ok_and(|raw| {
                    forwarded_bearer_token_digest(reviewed.credential_namespace.as_deref(), raw)
                        == reviewed.expected_principal
                })
            {
                return Box::pin(async {
                    Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "forwarded Kubernetes principal changed during reviewed operation; review the action again",
                    ).into())
                });
            }
            request.headers_mut().insert(AUTHORIZATION, value);
        }
        let future = self.inner.call(request);
        Box::pin(async move { future.await.map_err(Into::into) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use http::{Request, Response};
    use tower::ServiceExt;

    async fn sent(layer: &ForwardedBearerLayer, incoming: Option<&str>) -> Option<String> {
        let (service, mut handle) = tower_test::mock::pair::<Request<Body>, Response<Body>>();
        let mut service = layer.layer(service);
        let mut request = Request::builder().uri("/api");
        if let Some(value) = incoming {
            request = request.header(AUTHORIZATION, value);
        }
        let request = request.body(Body::empty()).unwrap();
        let call = tokio::spawn(async move { service.ready().await.unwrap().call(request).await });
        let (seen, reply) = handle.next_request().await.unwrap();
        reply.send_response(Response::new(Body::empty()));
        call.await.unwrap().unwrap();
        if let Some(value) = seen.headers().get(AUTHORIZATION)
            && layer.0.is_some()
        {
            assert!(value.is_sensitive());
        }
        seen.headers()
            .get(AUTHORIZATION)
            .map(|value| value.to_str().unwrap().to_owned())
    }

    #[tokio::test]
    async fn a_slot_replaces_the_authorization_header_only_in_forwarding_mode() {
        assert_eq!(
            sent(&ForwardedBearerLayer::passthrough(), Some("Bearer sa"))
                .await
                .as_deref(),
            Some("Bearer sa")
        );

        let slot = Arc::new(BearerSlot::default());
        let layer = ForwardedBearerLayer::session(Arc::clone(&slot));
        slot.set(Some(("user", u64::MAX)));
        assert_eq!(
            sent(&layer, Some("Bearer sa")).await.as_deref(),
            Some("Bearer user")
        );
        assert_eq!(sent(&layer, None).await.as_deref(), Some("Bearer user"));
    }

    #[tokio::test]
    async fn ordinary_clients_block_unusable_credentials_before_transport_and_allow_renewal() {
        let scope = SessionScope::new(None);
        let layer = Arc::clone(&scope)
            .run(async { layer_for(true) })
            .await
            .unwrap();
        let mut service = layer.layer(tower::service_fn(|_: Request<Body>| async {
            Ok::<_, tower::BoxError>(Response::new(Body::empty()))
        }));
        for invalid in [
            None,
            Some(("expired", 1)),
            Some(("", u64::MAX)),
            Some(("invalid secret", u64::MAX)),
            Some(("secret\n", u64::MAX)),
            Some(("secret,other", u64::MAX)),
        ] {
            scope.set_bearer(Some(("previous", u64::MAX)));
            scope.set_bearer(invalid);
            let request = Request::builder()
                .uri("/api")
                .header(AUTHORIZATION, "Bearer fallback")
                .body(Body::empty())
                .unwrap();
            let error = service
                .ready()
                .await
                .unwrap()
                .call(request)
                .await
                .unwrap_err();
            assert!(!error.to_string().contains("secret"));
        }
        scope.set_bearer(Some(("renewed", u64::MAX)));
        assert_eq!(sent(&layer, None).await.as_deref(), Some("Bearer renewed"));
    }

    #[test]
    fn forwarded_clients_strip_configured_credentials_and_inner_retries() {
        let mut config = kube::Config::new("https://cluster.invalid".parse().unwrap());
        config.default_retry = true;
        config.auth_info.username = Some("operator".into());
        configure_forwarding(&mut config);
        assert!(config.auth_info.username.is_none());
        assert!(!config.default_retry);
    }

    // Not through ENABLED: it is process-wide and never turns off, and the
    // other tests in this process build clients outside any scope.
    #[tokio::test]
    async fn each_scope_sends_its_own_token_and_no_scope_builds_nothing() {
        assert_eq!(
            layer_for(true).err().map(|error| error.kind),
            Some(AppErrorKind::Forbidden)
        );

        let alice = SessionScope::new(None);
        let bob = SessionScope::new(None);
        alice.set_bearer(Some(("alice", u64::MAX)));
        bob.set_bearer(Some(("bob", u64::MAX)));
        let alice_layer = Arc::clone(&alice)
            .run(async { layer_for(true) })
            .await
            .unwrap();
        let bob_layer = Arc::clone(&bob)
            .run(async { layer_for(true) })
            .await
            .unwrap();
        let unscoped_in_spawn = Arc::clone(&alice)
            .run(async { tokio::spawn(async { layer_for(true).is_err() }).await })
            .await
            .unwrap();
        assert!(unscoped_in_spawn, "tokio::spawn does not inherit a scope");

        assert_eq!(
            sent(&alice_layer, None).await.as_deref(),
            Some("Bearer alice")
        );
        assert_eq!(sent(&bob_layer, None).await.as_deref(), Some("Bearer bob"));

        alice.set_bearer(Some(("alice-renewed", u64::MAX)));
        assert_eq!(
            sent(&alice_layer, None).await.as_deref(),
            Some("Bearer alice-renewed")
        );
        assert_eq!(sent(&bob_layer, None).await.as_deref(), Some("Bearer bob"));
    }

    #[tokio::test]
    async fn bound_bearer_layer_fails_closed_when_slot_clears_expires_or_changes_principal() {
        let slot = Arc::new(BearerSlot::default());
        slot.set(Some(("alice-token-1", u64::MAX)));
        let expected = forwarded_bearer_token_digest(Some("oidc:alice"), "Bearer alice-token-1");
        let layer =
            ForwardedBearerLayer::bound(Arc::clone(&slot), Some("oidc:alice".into()), expected);

        let (service, mut handle) = tower_test::mock::pair::<Request<Body>, Response<Body>>();
        let mut service = layer.layer(service);

        // Exact same credential succeeds.
        let call = tokio::spawn({
            let mut service = service.clone();
            async move {
                service
                    .ready()
                    .await
                    .unwrap()
                    .call(Request::builder().uri("/api").body(Body::empty()).unwrap())
                    .await
            }
        });
        let (seen, reply) = handle.next_request().await.unwrap();
        reply.send_response(Response::new(Body::empty()));
        assert!(call.await.unwrap().is_ok());
        assert_eq!(
            seen.headers().get(AUTHORIZATION).unwrap().to_str().unwrap(),
            "Bearer alice-token-1"
        );

        // Replacing the token (even unexpired under the same namespace) fails
        // closed and forwards zero requests to the inner service.
        slot.set(Some(("alice-token-2", u64::MAX)));
        let err = service
            .ready()
            .await
            .unwrap()
            .call(Request::builder().uri("/api").body(Body::empty()).unwrap())
            .await
            .unwrap_err();
        assert!(err.to_string().contains("principal changed"));
        assert!(handle.poll_request().is_pending());

        // Cleared slot fails closed without sending any request.
        slot.set(None);
        let err = service
            .ready()
            .await
            .unwrap()
            .call(Request::builder().uri("/api").body(Body::empty()).unwrap())
            .await
            .unwrap_err();
        assert!(err.to_string().contains("missing or expired"));
        assert!(handle.poll_request().is_pending());

        // Expired slot fails closed without sending any request.
        slot.set(Some(("alice-token-3", 1)));
        let err = service
            .ready()
            .await
            .unwrap()
            .call(Request::builder().uri("/api").body(Body::empty()).unwrap())
            .await
            .unwrap_err();
        assert!(err.to_string().contains("missing or expired"));
        assert!(handle.poll_request().is_pending());
    }
}
