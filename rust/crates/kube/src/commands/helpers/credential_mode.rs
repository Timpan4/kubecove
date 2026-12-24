//! Whose credentials Kubernetes requests carry, fixed once at server startup.

use std::sync::OnceLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CredentialMode {
    /// The kubeconfig's own credentials.
    Kubeconfig,
    /// The signed-in user's ID token (ADR 0022).
    ForwardedBearer,
    /// The server's credentials with the session's impersonation headers (ADR 0056).
    Impersonation,
}

static MODE: OnceLock<CredentialMode> = OnceLock::new();
static IMPERSONATION_CONTEXT: OnceLock<String> = OnceLock::new();

/// Turns forwarding on for the rest of the process. Kubeconfig credentials
/// are then never sent, and a client can only be built inside a session
/// scope.
pub fn enable_forwarded_bearer() {
    set(CredentialMode::ForwardedBearer);
}

/// Turns impersonation on for the rest of the process. A client can only be built inside a
/// session scope that holds an identity, and only for `context`: startup checked the
/// server's privileges on that cluster alone.
pub fn enable_impersonation(context: String) {
    set(CredentialMode::Impersonation);
    IMPERSONATION_CONTEXT
        .set(context)
        .expect("impersonation is enabled once");
}

fn set(mode: CredentialMode) {
    assert_eq!(
        *MODE.get_or_init(|| mode),
        mode,
        "the credential mode is fixed at startup"
    );
}

pub(crate) fn credential_mode() -> CredentialMode {
    MODE.get().copied().unwrap_or(CredentialMode::Kubeconfig)
}

pub(crate) fn impersonation_context() -> Option<&'static str> {
    IMPERSONATION_CONTEXT.get().map(String::as_str)
}
