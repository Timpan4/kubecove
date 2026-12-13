//! Kubernetes-first `GitOps` inspection and reviewed Argo CD operations.

pub mod commands;
pub use commands::*;
pub use kubecove_kube::runtime;
pub use kubecove_models as models;

// Keep the existing provider for every client, including pinned Argo CD connections.
// Switching to a provider with post-quantum support changes the native build requirements.
#[expect(
    deprecated,
    reason = "rustls 0.23.48 deprecated ring for lacking post-quantum support"
)]
fn tls_provider() -> rustls::crypto::CryptoProvider {
    rustls::crypto::ring::default_provider()
}

/// Select the process-wide provider before building the first TLS client.
/// Subsequent calls leave the installed provider unchanged.
pub fn install_tls_provider() {
    let _ = tls_provider().install_default();
}
