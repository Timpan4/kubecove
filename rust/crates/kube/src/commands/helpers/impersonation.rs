//! Sends each Kubernetes request as the session's impersonated user (ADR 0039). A session
//! scope owns one slot; a client built in that scope reads it on every request, so ending
//! the session also stops clients that background tasks still hold.

use super::{
    credential_mode::{CredentialMode, credential_mode},
    session_scope::SessionScope,
};
use crate::commands::{
    deployment_cap,
    identity::{EffectiveIdentity, IMPERSONATE_HEADER_PREFIX},
};
use crate::models::{AppError, AppErrorKind, RequestRefused};
use kube::client::Body;
use std::{
    future::Future,
    pin::Pin,
    sync::{Arc, RwLock},
    task::{Context, Poll},
};
use tower::{BoxError, Layer, Service};

#[derive(Default)]
pub(crate) struct IdentitySlot(RwLock<IdentityState>);

#[derive(Default)]
enum IdentityState {
    #[default]
    Empty,
    Active(Arc<EffectiveIdentity>),
    Closed,
}

impl IdentitySlot {
    /// Sets the identity once. Repeating the same one is harmless; any other closes the slot,
    /// because caches and streams already belong to the first.
    pub(crate) fn activate(&self, identity: Arc<EffectiveIdentity>) -> bool {
        let mut state = self.0.write().expect("impersonation slot lock");
        match &*state {
            IdentityState::Empty => {
                *state = IdentityState::Active(identity);
                true
            }
            IdentityState::Active(current) if **current == *identity => true,
            IdentityState::Active(_) => {
                *state = IdentityState::Closed;
                false
            }
            IdentityState::Closed => false,
        }
    }

    pub(crate) fn close(&self) {
        *self.0.write().expect("impersonation slot lock") = IdentityState::Closed;
    }

    pub(crate) fn get(&self) -> Option<Arc<EffectiveIdentity>> {
        match &*self.0.read().expect("impersonation slot lock") {
            IdentityState::Active(identity) => Some(Arc::clone(identity)),
            IdentityState::Empty | IdentityState::Closed => None,
        }
    }
}

/// Removes every way the operator's kubeconfig could change who the server is. kube-client
/// appends configured impersonation headers, and a plugin runs an arbitrary program.
pub(crate) fn configure_server_account(config: &mut kube::Config) -> Result<(), AppError> {
    if config.auth_info.exec.is_some() || config.auth_info.auth_provider.is_some() {
        return Err(AppError::new(
            "per-user access does not run kubeconfig credential plugins; use a token file or client certificate for the server's account",
            AppErrorKind::Kubeconfig,
        ));
    }
    config.auth_info.impersonate = None;
    config.auth_info.impersonate_uid = None;
    config.auth_info.impersonate_groups = None;
    config.auth_info.impersonate_user_extra = None;
    // Retries inside kube-client would bypass the session check on the next attempt.
    config.default_retry = false;
    Ok(())
}

pub(crate) fn no_session_identity() -> AppError {
    AppError::new(
        "Kubernetes request outside a signed-in session",
        AppErrorKind::Forbidden,
    )
}

#[derive(Clone)]
pub(crate) struct ImpersonationLayer(Option<Binding>);

#[derive(Clone)]
struct Binding {
    /// `None` for the internal control client's own probes.
    slot: Option<Arc<IdentitySlot>>,
    identity: Arc<EffectiveIdentity>,
}

impl ImpersonationLayer {
    /// The layer for a client built now: the current scope's identity when impersonating, and
    /// a pass-through otherwise.
    pub(crate) fn current() -> Result<Self, AppError> {
        Self::for_mode(credential_mode(), SessionScope::current().as_deref())
    }

    pub(crate) fn for_mode(
        mode: CredentialMode,
        scope: Option<&SessionScope>,
    ) -> Result<Self, AppError> {
        if mode != CredentialMode::Impersonation {
            return Ok(Self(None));
        }
        let slot = scope.ok_or_else(no_session_identity)?.identity_slot();
        let identity = slot.get().ok_or_else(no_session_identity)?;
        Ok(Self(Some(Binding {
            slot: Some(slot),
            identity,
        })))
    }

    pub(crate) fn probe(identity: Arc<EffectiveIdentity>) -> Self {
        Self(Some(Binding {
            slot: None,
            identity,
        }))
    }
}

impl<S> Layer<S> for ImpersonationLayer {
    type Service = ImpersonationService<S>;

    fn layer(&self, inner: S) -> Self::Service {
        ImpersonationService {
            inner,
            binding: self.0.clone(),
        }
    }
}

#[derive(Clone)]
pub(crate) struct ImpersonationService<S> {
    inner: S,
    binding: Option<Binding>,
}

impl Binding {
    fn authorize(&self, request: &mut http::Request<Body>) -> Result<(), RequestRefused> {
        if let Some(slot) = &self.slot
            && slot.get().is_none_or(|current| *current != *self.identity)
        {
            return Err(RequestRefused(
                "the session's Kubernetes identity ended or changed".into(),
            ));
        }
        if let Some(refusal) = deployment_cap::request_refusal(request.method(), request.uri()) {
            return Err(RequestRefused(refusal));
        }
        let headers = request.headers_mut();
        let incoming = headers
            .keys()
            .filter(|name| name.as_str().starts_with(IMPERSONATE_HEADER_PREFIX))
            .cloned()
            .collect::<Vec<_>>();
        for name in incoming {
            headers.remove(name);
        }
        for (name, value) in self.identity.headers() {
            headers.append(name.clone(), value.clone());
        }
        Ok(())
    }
}

impl<S, B> Service<http::Request<Body>> for ImpersonationService<S>
where
    S: Service<http::Request<Body>, Response = http::Response<B>> + Send + 'static,
    S::Future: Send + 'static,
    S::Error: Into<BoxError>,
    B: Send + 'static,
{
    type Response = http::Response<B>;
    type Error = BoxError;
    type Future = Pin<Box<dyn Future<Output = Result<Self::Response, Self::Error>> + Send>>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.inner.poll_ready(cx).map_err(Into::into)
    }

    fn call(&mut self, mut request: http::Request<Body>) -> Self::Future {
        if let Some(binding) = &self.binding
            && let Err(refused) = binding.authorize(&mut request)
        {
            return Box::pin(async move { Err(refused.into()) });
        }
        let future = self.inner.call(request);
        Box::pin(async move { future.await.map_err(Into::into) })
    }
}

#[cfg(test)]
#[path = "impersonation_tests.rs"]
mod tests;
