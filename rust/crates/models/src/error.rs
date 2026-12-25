use crate::account::AccessRefusal;
use crate::credential::{CredentialFailure, CredentialIdentity, CredentialPluginError};
use serde::{Deserialize, Serialize};
use std::{error::Error, fmt, sync::Arc};

#[derive(Debug, thiserror::Error)]
#[error("workspace request cancelled")]
pub struct WorkspaceRequestCancelled;

/// A request `KubeCove` refused before sending it to Kubernetes, because the session's
/// identity is missing or this deployment does not allow the action (ADR 0056).
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct RequestRefused(pub String);

/// Stable categories serialized at the frontend boundary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AppErrorKind {
    AdmissionDenied,
    ArgoApi,
    ArgoConnection,
    ArgoInspection,
    ArgoOperationUnavailable,
    ArgoTunnel,
    ArgoTunnelForbidden,
    Cancelled,
    Cluster,
    ConfirmationRequired,
    CredentialUnavailable,
    FieldManagerConflict,
    Forbidden,
    ImmutableField,
    Internal,
    InvalidResource,
    Io,
    Kubeconfig,
    LiveSessionTargetUnavailable,
    Logs,
    Network,
    NotFound,
    ProviderDiscoveryUnavailable,
    Serialization,
    Session,
    Transport,
    UnsupportedOperation,
    #[serde(rename = "usage_metrics")]
    UsageMetrics,
    Validation,
}

impl AppErrorKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AdmissionDenied => "admissionDenied",
            Self::ArgoApi => "argoApi",
            Self::ArgoConnection => "argoConnection",
            Self::ArgoInspection => "argoInspection",
            Self::ArgoOperationUnavailable => "argoOperationUnavailable",
            Self::ArgoTunnel => "argoTunnel",
            Self::ArgoTunnelForbidden => "argoTunnelForbidden",
            Self::Cancelled => "cancelled",
            Self::Cluster => "cluster",
            Self::ConfirmationRequired => "confirmationRequired",
            Self::CredentialUnavailable => "credentialUnavailable",
            Self::FieldManagerConflict => "fieldManagerConflict",
            Self::Forbidden => "forbidden",
            Self::ImmutableField => "immutableField",
            Self::Internal => "internal",
            Self::InvalidResource => "invalidResource",
            Self::Io => "io",
            Self::Kubeconfig => "kubeconfig",
            Self::LiveSessionTargetUnavailable => "liveSessionTargetUnavailable",
            Self::Logs => "logs",
            Self::Network => "network",
            Self::NotFound => "notFound",
            Self::ProviderDiscoveryUnavailable => "providerDiscoveryUnavailable",
            Self::Serialization => "serialization",
            Self::Session => "session",
            Self::Transport => "transport",
            Self::UnsupportedOperation => "unsupportedOperation",
            Self::UsageMetrics => "usage_metrics",
            Self::Validation => "validation",
        }
    }
}

impl fmt::Display for AppErrorKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct AppError {
    pub message: String,
    pub kind: AppErrorKind,
    /// Set only for the desktop user's own credential plugin (ADR 0038).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential: Option<Box<CredentialFailure>>,
    /// Set when a verified sign-in may not open a session (ADR 0056).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access: Option<Box<AccessRefusal>>,
    // Sources stay in Rust, including when errors are cloned into read caches.
    #[serde(skip)]
    source: Option<Arc<dyn Error + Send + Sync>>,
}

impl AppError {
    pub fn new(message: impl Into<String>, kind: AppErrorKind) -> Self {
        Self {
            message: message.into(),
            kind,
            credential: None,
            access: None,
            source: None,
        }
    }

    /// Describes a credential failure raised while building a client, before
    /// any request could carry a [`CredentialPluginError`].
    #[must_use]
    pub fn with_credential_identity(mut self, identity: &CredentialIdentity) -> Self {
        if self.credential.is_none()
            && let Some(auth) = self
                .source
                .as_deref()
                .and_then(|source| auth_error(source as &(dyn Error + 'static)))
        {
            self.credential = Some(Box::new(identity.failure(auth)));
        }
        self
    }

    #[must_use]
    pub fn with_source(mut self, source: impl Error + Send + Sync + 'static) -> Self {
        self.source = Some(Arc::new(source));
        self
    }

    pub fn cancelled() -> Self {
        Self::new("request cancelled", AppErrorKind::Cancelled)
    }
}

impl fmt::Display for AppError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl fmt::Debug for AppError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AppError")
            .field("message", &self.message)
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

impl Error for AppError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.source
            .as_deref()
            .map(|source| source as &(dyn Error + 'static))
    }
}

impl From<kube::Error> for AppError {
    fn from(error: kube::Error) -> Self {
        Arc::new(error).into()
    }
}

/// For an error that several readers of one request share.
impl From<Arc<kube::Error>> for AppError {
    fn from(error: Arc<kube::Error>) -> Self {
        let mut app_error = if let Some(auth) = auth_error(&*error) {
            let mut credential_error =
                Self::new(auth_message(auth), AppErrorKind::CredentialUnavailable);
            credential_error.credential =
                credential_identity(&*error).map(|identity| Box::new(identity.failure(auth)));
            credential_error
        } else if let Some(refused) = request_refused(&*error) {
            Self::new(refused.0.clone(), AppErrorKind::Forbidden)
        } else {
            Self::new(error.to_string(), kube_error_kind(&error))
        };

        app_error.source = Some(error);
        app_error
    }
}

fn credential_identity<'a>(error: &'a (dyn Error + 'static)) -> Option<&'a CredentialIdentity> {
    let mut current = Some(error);
    while let Some(source) = current {
        if let Some(tagged) = source.downcast_ref::<CredentialPluginError>() {
            return Some(tagged.identity());
        }
        current = source.source();
    }
    None
}

fn request_refused<'a>(error: &'a (dyn Error + 'static)) -> Option<&'a RequestRefused> {
    let mut current = Some(error);
    while let Some(source) = current {
        if let Some(refused) = source.downcast_ref::<RequestRefused>() {
            return Some(refused);
        }
        current = source.source();
    }
    None
}

/// Whether an error proves that no request left this process: the connection was not made, or
/// `KubeCove` refused the request because the session's identity ended or its token is gone.
pub fn never_sent(error: &(dyn Error + 'static)) -> bool {
    let mut current = Some(error);
    while let Some(source) = current {
        if source.is::<RequestRefused>() {
            return true;
        }
        if let Some(io) = source.downcast_ref::<std::io::Error>()
            && matches!(
                io.kind(),
                std::io::ErrorKind::ConnectionRefused | std::io::ErrorKind::PermissionDenied
            )
        {
            return true;
        }
        current = source.source();
    }
    false
}

/// Whether a client error's chain holds a Kubernetes authentication failure.
pub fn is_auth_error(error: &(dyn Error + 'static)) -> bool {
    auth_error(error).is_some()
}

fn auth_error<'a>(error: &'a (dyn Error + 'static)) -> Option<&'a kube::client::AuthError> {
    let mut current = Some(error);
    while let Some(source) = current {
        if let Some(auth) = source.downcast_ref::<kube::client::AuthError>() {
            return Some(auth);
        }
        // Transparent error wrappers may skip the auth enum in their source chain.
        if let Some(kube::Error::Auth(auth)) = source.downcast_ref::<kube::Error>() {
            return Some(auth);
        }
        current = source.source();
    }
    None
}

fn auth_message(error: &kube::client::AuthError) -> String {
    use kube::client::AuthError;
    match error {
        AuthError::AuthExecStart(error) if error.kind() == std::io::ErrorKind::NotFound =>
            "The kubeconfig credential plugin command could not be found. Check its command path and KubeCove's PATH.".into(),
        AuthError::AuthExecStart(_) => "The kubeconfig credential plugin could not be started.".into(),
        AuthError::AuthExecRun { out, .. } => out.status.code().map_or_else(
            || "The kubeconfig credential plugin was terminated.".into(),
            |code| format!("The kubeconfig credential plugin exited with status {code}."),
        ),
        _ => "Kubernetes credentials could not be obtained. Check the selected context's credential provider, then retry.".into(),
    }
}

impl From<kube::config::KubeconfigError> for AppError {
    fn from(error: kube::config::KubeconfigError) -> Self {
        Self::new(error.to_string(), AppErrorKind::Kubeconfig).with_source(error)
    }
}

/// Classify transport failures by their types, never by remote message text.
pub fn kube_error_kind(error: &kube::Error) -> AppErrorKind {
    if auth_error(error).is_some() {
        return AppErrorKind::CredentialUnavailable;
    }
    if request_refused(error).is_some() {
        return AppErrorKind::Forbidden;
    }
    let mut current: Option<&(dyn Error + 'static)> = Some(error);
    while let Some(source) = current {
        if source.is::<WorkspaceRequestCancelled>() {
            return AppErrorKind::Cancelled;
        }
        if let Some(error) = source.downcast_ref::<std::io::Error>() {
            use std::io::ErrorKind;
            if matches!(
                error.kind(),
                ErrorKind::ConnectionRefused
                    | ErrorKind::ConnectionReset
                    | ErrorKind::ConnectionAborted
                    | ErrorKind::NotConnected
                    | ErrorKind::TimedOut
                    | ErrorKind::AddrNotAvailable
                    | ErrorKind::NetworkUnreachable
                    | ErrorKind::HostUnreachable
            ) {
                return AppErrorKind::Network;
            }
        }
        current = source.source();
    }
    match error {
        kube::Error::Api(status) => status_kind(status),
        kube::Error::InferConfig(_) | kube::Error::InferKubeconfig(_) | kube::Error::Auth(_) => {
            AppErrorKind::Kubeconfig
        }
        kube::Error::Discovery(_) => AppErrorKind::ProviderDiscoveryUnavailable,
        kube::Error::SerdeError(_) | kube::Error::FromUtf8(_) => AppErrorKind::Serialization,
        kube::Error::HyperError(_)
        | kube::Error::Service(_)
        | kube::Error::RustlsTls(_)
        | kube::Error::TlsRequired => AppErrorKind::Network,
        _ => AppErrorKind::Cluster,
    }
}

fn status_kind(status: &kube::core::Status) -> AppErrorKind {
    if status.details.as_ref().is_some_and(|details| {
        details
            .causes
            .iter()
            .any(|cause| cause.reason == "FieldManagerConflict")
    }) {
        return AppErrorKind::FieldManagerConflict;
    }
    if status.code == 403 || status.reason == "Forbidden" {
        return AppErrorKind::Forbidden;
    }
    if status.code == 404 || status.reason == "NotFound" {
        return AppErrorKind::NotFound;
    }
    if status.code == 422 || status.reason == "Invalid" {
        // Preserve legacy admission guidance carried only in Status.message.
        // This presentation category must not authorize, retry, or cancel work.
        let message = status.message.to_ascii_lowercase();
        if message.contains("admission webhook")
            || message.contains("denied the request")
            || message.contains("violates")
            || message.contains("podsecurity")
        {
            return AppErrorKind::AdmissionDenied;
        }
        return AppErrorKind::InvalidResource;
    }
    AppErrorKind::Cluster
}

#[cfg(test)]
#[path = "error_auth_tests.rs"]
mod auth_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use kube::core::Status;

    fn status(code: u16, reason: &str, message: &str) -> kube::Error {
        kube::Error::Api(Box::new(Status {
            code,
            reason: reason.into(),
            message: message.into(),
            ..Default::default()
        }))
    }

    #[test]
    fn classifies_status_without_reading_message() {
        for (code, reason, kind) in [
            (403, "Forbidden", AppErrorKind::Forbidden),
            (404, "NotFound", AppErrorKind::NotFound),
            (422, "Invalid", AppErrorKind::InvalidResource),
        ] {
            assert_eq!(
                AppError::from(status(code, reason, "untrusted description")).kind,
                kind
            );
        }
    }

    #[test]
    fn error_text_cannot_turn_transport_failure_into_forbidden() {
        let error = kube::Error::Service(Box::new(std::io::Error::new(
            std::io::ErrorKind::ConnectionRefused,
            "cannot connect to forbidden.example:403",
        )));
        assert_eq!(AppError::from(error).kind, AppErrorKind::Network);
    }

    #[test]
    fn cancellation_survives_transport_wrapping_and_clone() {
        let error = AppError::from(kube::Error::Service(Box::new(WorkspaceRequestCancelled)));
        let cloned = error.clone();
        assert_eq!(cloned.kind, AppErrorKind::Cancelled);
        let source = cloned
            .source()
            .unwrap()
            .downcast_ref::<kube::Error>()
            .unwrap();
        assert!(source.source().unwrap().is::<WorkspaceRequestCancelled>());
    }

    #[test]
    fn serialized_error_has_only_stable_message_and_kind() {
        let error = AppError::new("safe description", AppErrorKind::Network)
            .with_source(std::io::Error::other("backend-only detail"));
        let value = serde_json::to_value(&error).unwrap();
        assert_eq!(
            value,
            serde_json::json!({"message":"safe description","kind":"network"})
        );
        let decoded: AppError = serde_json::from_value(value).unwrap();
        assert_eq!(decoded.kind, AppErrorKind::Network);
        assert!(decoded.source().is_none());
    }

    #[test]
    fn preserves_admission_guidance_for_invalid_status() {
        let error = AppError::from(status(
            422,
            "Invalid",
            "admission webhook \"policy\" denied the request",
        ));
        assert_eq!(error.kind, AppErrorKind::AdmissionDenied);
        assert_eq!(
            serde_json::to_value(error).unwrap()["kind"],
            "admissionDenied"
        );
        assert_eq!(
            AppError::from(status(403, "Forbidden", "admission webhook")).kind,
            AppErrorKind::Forbidden
        );
    }

    #[test]
    fn only_a_request_that_never_left_counts_as_never_sent() {
        let refused = kube::Error::Service(Box::new(RequestRefused("identity ended".into())));
        assert!(never_sent(&refused));
        let io = |kind| kube::Error::Service(Box::new(std::io::Error::from(kind)));
        assert!(never_sent(&io(std::io::ErrorKind::ConnectionRefused)));
        // The API server may have stored the change before the connection broke.
        assert!(!never_sent(&io(std::io::ErrorKind::ConnectionReset)));
        assert!(!never_sent(&io(std::io::ErrorKind::TimedOut)));
    }
}
