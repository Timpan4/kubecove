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

#[derive(Default)]
pub(crate) struct BearerSlot(RwLock<Option<(HeaderValue, u64)>>);

impl BearerSlot {
    pub(crate) fn set(&self, token: Option<(&str, u64)>) {
        let value = token.and_then(|(token, expires_unix)| {
            let mut value = HeaderValue::from_str(&format!("Bearer {token}")).ok()?;
            value.set_sensitive(true);
            Some((value, expires_unix))
        });
        *self.0.write().expect("forwarded bearer lock") = value;
    }

    pub(crate) fn get(&self) -> Option<HeaderValue> {
        let mut slot = self.0.write().expect("forwarded bearer lock");
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        if slot
            .as_ref()
            .is_some_and(|(_, expires)| !now.is_ok_and(|now| now.as_secs() < *expires))
        {
            *slot = None;
        }
        slot.as_ref().map(|(value, _)| value.clone())
    }
}

/// The layer for a client built now: the current scope's slot when
/// forwarding, and a pass-through otherwise.
pub(crate) fn forwarded_bearer_layer() -> Result<ForwardedBearerLayer, AppError> {
    layer_for(forwarded_bearer_enabled())
}

fn layer_for(enabled: bool) -> Result<ForwardedBearerLayer, AppError> {
    if !enabled {
        return Ok(ForwardedBearerLayer(None));
    }
    // Without a scope there is no user to act as. The kubeconfig's own
    // credentials are already stripped, so refuse instead of going anonymous.
    let scope = SessionScope::current().ok_or_else(|| {
        AppError::new(
            "Kubernetes request outside a signed-in session",
            AppErrorKind::Forbidden,
        )
    })?;
    Ok(ForwardedBearerLayer(Some(scope.bearer_slot())))
}

#[derive(Clone)]
pub(crate) struct ForwardedBearerLayer(Option<Arc<BearerSlot>>);

impl<S> Layer<S> for ForwardedBearerLayer {
    type Service = ForwardedBearerService<S>;

    fn layer(&self, inner: S) -> Self::Service {
        ForwardedBearerService {
            inner,
            slot: self.0.clone(),
        }
    }
}

#[derive(Clone)]
pub(crate) struct ForwardedBearerService<S> {
    inner: S,
    slot: Option<Arc<BearerSlot>>,
}

impl<S> Service<http::Request<Body>> for ForwardedBearerService<S>
where
    S: Service<http::Request<Body>>,
{
    type Response = S::Response;
    type Error = S::Error;
    type Future = S::Future;

    fn poll_ready(
        &mut self,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Result<(), Self::Error>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, mut request: http::Request<Body>) -> Self::Future {
        if let Some(slot) = &self.slot {
            let headers = request.headers_mut();
            headers.remove(AUTHORIZATION);
            if let Some(value) = slot.get() {
                headers.insert(AUTHORIZATION, value);
            }
        }
        self.inner.call(request)
    }
}

/// Forwarded-bearer middleware for reviewed operations: re-validates the
/// session's bearer principal on every request dispatch and fails closed
/// instead of sending unauthenticated or mismatched-principal traffic.
#[derive(Clone)]
pub(crate) struct BoundForwardedBearerLayer(Option<BoundBearerBinding>);

#[derive(Clone)]
struct BoundBearerBinding {
    slot: Arc<BearerSlot>,
    credential_namespace: Option<String>,
    expected_principal: [u8; 32],
}

impl BoundForwardedBearerLayer {
    pub(crate) fn passthrough() -> Self {
        Self(None)
    }

    pub(crate) fn bound(
        slot: Arc<BearerSlot>,
        credential_namespace: Option<String>,
        expected_principal: [u8; 32],
    ) -> Self {
        Self(Some(BoundBearerBinding {
            slot,
            credential_namespace,
            expected_principal,
        }))
    }
}

impl<S> Layer<S> for BoundForwardedBearerLayer {
    type Service = BoundForwardedBearerService<S>;

    fn layer(&self, inner: S) -> Self::Service {
        BoundForwardedBearerService {
            inner,
            binding: self.0.clone(),
        }
    }
}

#[derive(Clone)]
pub(crate) struct BoundForwardedBearerService<S> {
    inner: S,
    binding: Option<BoundBearerBinding>,
}

impl<S, B> Service<http::Request<Body>> for BoundForwardedBearerService<S>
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
                    Err(Box::new(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "forwarded Kubernetes credential is missing or expired; review the action again",
                    )) as BoxError)
                });
            };
            let Ok(raw) = value.to_str() else {
                return Box::pin(async {
                    Err(Box::new(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "forwarded Kubernetes credential header is invalid",
                    )) as BoxError)
                });
            };
            let current =
                forwarded_bearer_token_digest(binding.credential_namespace.as_deref(), raw);
            if current != binding.expected_principal {
                return Box::pin(async {
                    Err(Box::new(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "forwarded Kubernetes principal changed during reviewed operation; review the action again",
                    )) as BoxError)
                });
            }
            let headers = request.headers_mut();
            headers.remove(AUTHORIZATION);
            headers.insert(AUTHORIZATION, value);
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
        seen.headers()
            .get(AUTHORIZATION)
            .map(|value| value.to_str().unwrap().to_owned())
    }

    #[tokio::test]
    async fn a_slot_replaces_or_strips_the_authorization_header() {
        assert_eq!(
            sent(&ForwardedBearerLayer(None), Some("Bearer sa"))
                .await
                .as_deref(),
            Some("Bearer sa")
        );

        let slot = Arc::new(BearerSlot::default());
        let layer = ForwardedBearerLayer(Some(Arc::clone(&slot)));
        slot.set(Some(("user", u64::MAX)));
        assert_eq!(
            sent(&layer, Some("Bearer sa")).await.as_deref(),
            Some("Bearer user")
        );
        assert_eq!(sent(&layer, None).await.as_deref(), Some("Bearer user"));

        slot.set(None);
        assert_eq!(sent(&layer, Some("Bearer sa")).await, None);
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
        let layer = BoundForwardedBearerLayer::bound(
            Arc::clone(&slot),
            Some("oidc:alice".into()),
            expected,
        );

        let (service, mut handle) = tower_test::mock::pair::<Request<Body>, Response<Body>>();
        let mut service = layer.layer(service);

        // Same principal refresh succeeds.
        slot.set(Some(("alice-token-2", u64::MAX)));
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
            "Bearer alice-token-2"
        );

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

        // Valid, unexpired replacement token for a different principal fails closed
        // and forwards zero requests to the inner service.
        let jwt_alice = format!(
            "{}.{}.sig1",
            base64::Engine::encode(
                &base64::engine::general_purpose::URL_SAFE_NO_PAD,
                br#"{"alg":"RS256"}"#
            ),
            base64::Engine::encode(
                &base64::engine::general_purpose::URL_SAFE_NO_PAD,
                br#"{"iss":"https://idp.example","sub":"alice","exp":2000000000}"#
            ),
        );
        let jwt_bob = format!(
            "{}.{}.sig2",
            base64::Engine::encode(
                &base64::engine::general_purpose::URL_SAFE_NO_PAD,
                br#"{"alg":"RS256"}"#
            ),
            base64::Engine::encode(
                &base64::engine::general_purpose::URL_SAFE_NO_PAD,
                br#"{"iss":"https://idp.example","sub":"bob","exp":2000000000}"#
            ),
        );
        let jwt_slot = Arc::new(BearerSlot::default());
        jwt_slot.set(Some((&jwt_alice, u64::MAX)));
        let jwt_expected =
            forwarded_bearer_token_digest(Some("oidc:alice"), &format!("Bearer {jwt_alice}"));
        let jwt_layer = BoundForwardedBearerLayer::bound(
            Arc::clone(&jwt_slot),
            Some("oidc:alice".into()),
            jwt_expected,
        );
        let (jwt_service, mut jwt_handle) =
            tower_test::mock::pair::<Request<Body>, Response<Body>>();
        let mut jwt_service = jwt_layer.layer(jwt_service);
        jwt_slot.set(Some((&jwt_bob, u64::MAX)));
        let err = jwt_service
            .ready()
            .await
            .unwrap()
            .call(Request::builder().uri("/api").body(Body::empty()).unwrap())
            .await
            .unwrap_err();
        assert!(err.to_string().contains("principal changed"));
        assert!(jwt_handle.poll_request().is_pending());
    }
}
