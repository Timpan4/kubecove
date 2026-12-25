//! Client construction for each intent over the session's client caches
//! (ADR 0009). Finite clients belong to the rotating generation; confirmed
//! operations and live clients use their own non-rotating caches.

use super::{
    ClientIntent, ConnectionFingerprint,
    credential_identity::{self, CredentialTagLayer},
    fingerprint::fingerprint_kubeconfig_with_principal,
};
use crate::commands::helpers::{
    client_cache::{CachedClient, ClientGeneration},
    session_scope::SessionScope,
};
use crate::{
    commands::{
        helpers::{
            apply_credential_mode_for, client_cache,
            client_cancellation::RequestCancellationLayer,
            credential_mode::{CredentialMode, credential_mode},
            forwarded_bearer::{ForwardedBearerLayer, forwarded_bearer_layer},
            http_activity::{HTTP_ACTIVITY, HttpActivityLayer},
            impersonation::{ImpersonationLayer, identity_in},
            read_stall::ReadStallLayer,
        },
        kubeconfig::{Fallback, KubeconfigOrigin, KubeconfigSource},
        remote_clusters::{self, RemoteCluster},
    },
    models::{AppError, AppErrorKind},
};
use kube::{Client, Config, client::ClientBuilder, config::KubeConfigOptions};
use std::{future::Future, sync::Arc, time::Duration};
use tokio_util::sync::CancellationToken;

/// How long a request in flight may wait on a stalled server. The desktop
/// remote client also bounds its sign-in revocation with it.
pub const REQUEST_READ_TIMEOUT: Duration = Duration::from_secs(30);

enum ClientPath {
    Finite(ClientGeneration),
    Operation,
    Live,
}

impl ClientPath {
    fn cancellation(&self) -> Option<&CancellationToken> {
        match self {
            Self::Finite(generation) => Some(&generation.token),
            Self::Operation | Self::Live => None,
        }
    }

    fn lookup(&self, source: &str, context: &str, fingerprint: u64) -> Option<CachedClient> {
        match self {
            Self::Finite(generation) => {
                client_cache::lookup_client(source, context, fingerprint, generation.id)
            }
            Self::Operation => client_cache::lookup_operation_client(source, context, fingerprint),
            Self::Live => client_cache::lookup_live_client(source, context, fingerprint),
        }
    }

    fn store(
        &self,
        source: String,
        context: String,
        fingerprint: u64,
        client: Client,
    ) -> Result<CachedClient, AppError> {
        let client = CachedClient::from(client);
        match self {
            Self::Finite(generation) => {
                if !client_cache::store_client(
                    source,
                    context,
                    fingerprint,
                    generation.id,
                    client.clone(),
                ) {
                    return Err(AppError::cancelled());
                }
            }
            Self::Operation => {
                client_cache::store_operation_client(source, context, fingerprint, client.clone());
            }
            Self::Live => {
                client_cache::store_live_client(source, context, fingerprint, client.clone());
            }
        }
        Ok(client)
    }
}

/// A session scope has one identity for life, so this only guards against a scope being
/// reused by mistake.
fn session_identity_fingerprint(remote: Option<&RemoteCluster>) -> u64 {
    SessionScope::current()
        .and_then(|scope| scope.identities())
        .and_then(|identities| identity_in(&identities, remote).ok())
        .map_or(0, |identity| {
            let mut bytes = [0; 8];
            bytes.copy_from_slice(&identity.digest()[..8]);
            u64::from_be_bytes(bytes)
        })
}

/// By default kube resends every method after a 429, 503 or 504. A write that was stored before
/// such an answer would run twice, and the second answer would hide the first one's result.
fn configure_retry(config: &mut Config, path: &ClientPath) {
    if matches!(path, ClientPath::Operation) {
        config.default_retry = false;
    }
}

pub(super) async fn client(
    source: &KubeconfigSource,
    source_key: &str,
    intent: ClientIntent,
    cluster_context: &str,
) -> Result<CachedClient, AppError> {
    let fallback = match intent {
        ClientIntent::Read | ClientIntent::Stream => Fallback::Allow,
        ClientIntent::Preview | ClientIntent::ConfirmedOperation | ClientIntent::LiveSession => {
            source.ensure_configured_sources_load()?;
            Fallback::Refuse
        }
    };
    let path = match intent {
        ClientIntent::Read | ClientIntent::Preview => {
            ClientPath::Finite(client_cache::finite_client_generation())
        }
        ClientIntent::ConfirmedOperation => ClientPath::Operation,
        ClientIntent::LiveSession | ClientIntent::Stream => ClientPath::Live,
    };
    let cancellation = path.cancellation().cloned();
    let build = Box::pin(async {
        let remote = remote_clusters::find(credential_mode(), cluster_context);
        let connection = match &remote {
            Some(remote) => remote.fingerprint(),
            None => client_cache::fingerprint_files(&source.effective_kubeconfig_paths()),
        };
        let fingerprint = connection ^ session_identity_fingerprint(remote.as_deref());
        if let Some(client) = path.lookup(source_key, cluster_context, fingerprint) {
            return Ok(client);
        }
        let gate = client_cache::client_build_gate(source_key, cluster_context);
        let guard = gate.lock_owned().await;
        if let Some(client) = path.lookup(source_key, cluster_context, fingerprint) {
            return Ok(client);
        }
        let (mut config, origin) = match &remote {
            Some(remote) => (remote.config().await?, KubeconfigOrigin::default()),
            None => source.config_for_context(cluster_context, fallback).await?,
        };
        configure_retry(&mut config, &path);
        // Task locals do not propagate to blocking workers. Capture the bearer
        // layer and cache owner before crossing that boundary.
        let bearer = forwarded_bearer_layer()?;
        let impersonation = ImpersonationLayer::current(remote.as_deref())?;
        let scope = SessionScope::current_or_process();
        #[cfg(all(
            feature = "credential-plugin-path",
            any(target_os = "linux", target_os = "macos")
        ))]
        if matches!(scope.source_policy(), super::SourcePolicy::Local) {
            super::plugin_path::apply(&mut config).await;
        }
        // Plugin detail reaches only the desktop user's own kubeconfig (ADR 0038).
        let identity = config
            .auth_info
            .exec
            .as_ref()
            .filter(|_| matches!(scope.source_policy(), super::SourcePolicy::Local))
            .map(|exec| {
                Arc::new(credential_identity::identity(
                    &origin,
                    cluster_context,
                    exec,
                ))
            });
        let tag = CredentialTagLayer::new(identity.clone());
        let source_key = source_key.to_owned();
        let cluster_context = cluster_context.to_owned();
        tokio::task::spawn_blocking(move || {
            let _guard = guard;
            if path
                .cancellation()
                .is_some_and(CancellationToken::is_cancelled)
            {
                return Err(AppError::cancelled());
            }
            // The first plugin run happens here; later refreshes go through `tag`.
            let builder = ClientBuilder::try_from(config)
                .map_err(|error| match &identity {
                    Some(identity) => AppError::from(error).with_credential_identity(identity),
                    None => AppError::from(error),
                })?
                .with_layer(&tag);
            // The stall limit is per request, not a socket read timeout, so
            // idle pooled connections survive between bursts of reads.
            let stall = ReadStallLayer::new(REQUEST_READ_TIMEOUT);
            let client = match &path {
                // Only finite reads count toward load network time. Live watches
                // stay open for minutes and would make the busy clock meaningless.
                ClientPath::Finite(generation) => builder
                    .with_layer(&stall)
                    .with_layer(&HttpActivityLayer::new(&HTTP_ACTIVITY))
                    .with_layer(&RequestCancellationLayer::new(generation.token.clone()))
                    .with_layer(&bearer)
                    .with_layer(&impersonation)
                    .build(),
                ClientPath::Operation => builder
                    .with_layer(&stall)
                    .with_layer(&bearer)
                    .with_layer(&impersonation)
                    .build(),
                ClientPath::Live => builder
                    .with_layer(&bearer)
                    .with_layer(&impersonation)
                    .build(),
            };
            scope.run_sync(|| path.store(source_key, cluster_context, fingerprint, client))
        })
        .await
        .map_err(|_| {
            AppError::new(
                "Kubernetes client construction failed.",
                AppErrorKind::Internal,
            )
        })?
    });
    match cancellation {
        Some(token) => resolve_before_cancel(build, &token).await,
        None => build.await,
    }
}

/// Resolves one kubeconfig snapshot on a blocking worker, computes its
/// `ConnectionFingerprint`, verifies `expected` before building any client or
/// invoking exec plugins, and constructs a non-cached client bound to that
/// exact snapshot and to the session's principal in the per-user modes.
pub(super) async fn bound_client(
    source: Arc<KubeconfigSource>,
    source_key: &str,
    intent: ClientIntent,
    cluster_context: &str,
    expected: Option<&ConnectionFingerprint>,
) -> Result<(Client, ConnectionFingerprint), AppError> {
    bound_client_with_mode(
        source,
        source_key,
        intent,
        cluster_context,
        expected,
        credential_mode(),
    )
    .await
}

async fn bound_client_with_mode(
    source: Arc<KubeconfigSource>,
    source_key: &str,
    intent: ClientIntent,
    cluster_context: &str,
    expected: Option<&ConnectionFingerprint>,
    mode: CredentialMode,
) -> Result<(Client, ConnectionFingerprint), AppError> {
    let path = match intent {
        ClientIntent::Preview => ClientPath::Finite(client_cache::finite_client_generation()),
        ClientIntent::ConfirmedOperation => ClientPath::Operation,
        _ => {
            return Err(AppError::new(
                "bound client is only supported for preview and confirmed operations",
                AppErrorKind::Internal,
            ));
        }
    };
    let cancellation = path.cancellation().cloned();
    let current_scope = SessionScope::current();
    #[cfg(all(
        feature = "credential-plugin-path",
        any(target_os = "linux", target_os = "macos")
    ))]
    let scope_or_process = SessionScope::current_or_process();
    let source_key_owned = source_key.to_owned();
    let cluster_context_owned = cluster_context.to_owned();
    let expected_owned = expected.cloned();

    let build = Box::pin(async move {
        let scope_for_snapshot = current_scope.clone();
        let context_for_snapshot = cluster_context_owned.clone();
        let remote = remote_clusters::find(mode, &cluster_context_owned);
        let remote_for_snapshot = remote.clone();
        let (kubeconfig, fingerprint, bound_principal) = tokio::task::spawn_blocking(move || {
            let remote = remote_for_snapshot.as_deref();
            let mut kubeconfig = match remote {
                Some(remote) => remote.kubeconfig()?,
                None => source.read_kubeconfig_for_operation()?,
            };
            let (fingerprint, bound_principal) = fingerprint_kubeconfig_with_principal(
                &source_key_owned,
                &context_for_snapshot,
                &mut kubeconfig,
                mode,
                scope_for_snapshot.as_deref(),
                remote,
            )?;
            if let Some(expected) = expected_owned.as_ref()
                && &fingerprint != expected
            {
                return Err(AppError::new(
                    "resolved cluster connection changed since the action was reviewed; review the action again",
                    AppErrorKind::Validation,
                ));
            }
            Ok((kubeconfig, fingerprint, bound_principal))
        })
        .await
        .map_err(|_| {
            AppError::new(
                "Kubernetes connection verification failed.",
                AppErrorKind::Internal,
            )
        })??;

        let mut config = if remote.is_some() {
            remote_clusters::config(kubeconfig, &cluster_context_owned).await?
        } else {
            let options = KubeConfigOptions {
                context: Some(cluster_context_owned.clone()),
                ..Default::default()
            };
            let mut config = Config::from_custom_kubeconfig(kubeconfig, &options)
                .await
                .map_err(AppError::from)?;
            apply_credential_mode_for(mode, &mut config, &cluster_context_owned)?;
            config
        };
        configure_retry(&mut config, &path);
        let impersonation =
            ImpersonationLayer::for_mode(mode, current_scope.as_deref(), remote.as_deref())?;
        #[cfg(all(
            feature = "credential-plugin-path",
            any(target_os = "linux", target_os = "macos")
        ))]
        if matches!(scope_or_process.source_policy(), super::SourcePolicy::Local) {
            super::plugin_path::apply(&mut config).await;
        }

        let bound_bearer = match (mode, current_scope, bound_principal) {
            (CredentialMode::ForwardedBearer, Some(scope), Some(principal)) => {
                ForwardedBearerLayer::bound(
                    scope.bearer_slot(),
                    scope.credential_namespace().map(str::to_owned),
                    principal,
                )
            }
            (CredentialMode::ForwardedBearer, _, _) => {
                return Err(AppError::new(
                    "Kubernetes request outside a signed-in session",
                    AppErrorKind::Forbidden,
                ));
            }
            _ => ForwardedBearerLayer::passthrough(),
        };

        let client = tokio::task::spawn_blocking(move || {
            if path
                .cancellation()
                .is_some_and(CancellationToken::is_cancelled)
            {
                return Err(AppError::cancelled());
            }
            let builder = ClientBuilder::try_from(config).map_err(AppError::from)?;
            let stall = ReadStallLayer::new(REQUEST_READ_TIMEOUT);
            let client = match &path {
                ClientPath::Finite(generation) => builder
                    .with_layer(&stall)
                    .with_layer(&HttpActivityLayer::new(&HTTP_ACTIVITY))
                    .with_layer(&RequestCancellationLayer::new(generation.token.clone()))
                    .with_layer(&bound_bearer)
                    .with_layer(&impersonation)
                    .build(),
                ClientPath::Operation => builder
                    .with_layer(&stall)
                    .with_layer(&bound_bearer)
                    .with_layer(&impersonation)
                    .build(),
                ClientPath::Live => unreachable!("bound_client rejects live intent"),
            };
            Ok(client)
        })
        .await
        .map_err(|_| {
            AppError::new(
                "Kubernetes client construction failed.",
                AppErrorKind::Internal,
            )
        })??;

        Ok((client, fingerprint))
    });

    match cancellation {
        Some(token) => resolve_before_cancel(build, &token).await,
        None => build.await,
    }
}

async fn resolve_before_cancel<T, F>(
    future: F,
    cancellation: &CancellationToken,
) -> Result<T, AppError>
where
    F: Future<Output = Result<T, AppError>>,
{
    tokio::select! {
        biased;
        () = cancellation.cancelled() => Err(AppError::cancelled()),
        result = future => result,
    }
}

#[cfg(test)]
#[path = "exec_tests.rs"]
mod exec_tests;

#[cfg(test)]
#[path = "credential_failure_tests.rs"]
mod credential_failure_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::AppErrorKind;

    #[tokio::test]
    async fn cancellation_interrupts_pending_config_resolution() {
        let cancellation = CancellationToken::new();
        let waiting = resolve_before_cancel(
            std::future::pending::<Result<(), AppError>>(),
            &cancellation,
        );
        cancellation.cancel();

        let error = waiting.await.expect_err("resolution should be cancelled");

        assert_eq!(error.kind, AppErrorKind::Cancelled);
    }

    #[tokio::test]
    async fn bound_forwarded_client_does_not_retry_retryable_status_after_bearer_is_cleared() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tokio::{
            io::{AsyncReadExt, AsyncWriteExt},
            net::TcpListener,
        };

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let [clusters, contexts, users, current] = [
            ["cluster", "s"],
            ["context", "s"],
            ["user", "s"],
            ["current", "-context"],
        ]
        .map(|parts| parts.concat());
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let kc_path = std::env::temp_dir().join(format!("kubecove-bound-retry-{nanos}.yaml"));
        std::fs::write(
            &kc_path,
            format!(
                "apiVersion: v1\nkind: Config\n{current}: dev\n{clusters}:\n- name: c1\n  cluster:\n    server: http://{addr}\n{contexts}:\n- name: dev\n  context:\n    cluster: c1\n    user: u1\n{users}:\n- name: u1\n  user: {{}}\n"
            ),
        )
        .expect("write kubeconfig");

        let scope = SessionScope::new(Some("oidc:alice".into()));
        scope.set_bearer(Some(("alice-exact-token", u64::MAX)));
        let source = Arc::new(KubeconfigSource::from_e2e_path(kc_path.clone()));

        let (client, _) = Arc::clone(&scope)
            .run(bound_client_with_mode(
                source,
                "src-retry",
                ClientIntent::ConfirmedOperation,
                "dev",
                None,
                CredentialMode::ForwardedBearer,
            ))
            .await
            .expect("bound forwarded client");

        let hits = Arc::new(AtomicUsize::new(0));
        let hits_server = Arc::clone(&hits);
        let scope_server = Arc::clone(&scope);
        let server = tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let attempt = hits_server.fetch_add(1, Ordering::SeqCst) + 1;
                let mut received = Vec::new();
                let mut buf = [0u8; 4096];
                while !received.windows(4).any(|window| window == b"\r\n\r\n") {
                    let read = socket.read(&mut buf).await.expect("read request");
                    if read == 0 {
                        break;
                    }
                    received.extend_from_slice(&buf[..read]);
                }
                if attempt == 1 {
                    // Clear bearer while the first retryable 503 response is sent.
                    scope_server.set_bearer(None);
                }
                let body = r#"{"kind":"Status","apiVersion":"v1","status":"Failure","message":"unavailable","code":503}"#;
                let response = format!(
                    "HTTP/1.1 503 Service Unavailable\r\nretry-after: 0\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                socket
                    .write_all(response.as_bytes())
                    .await
                    .expect("write 503 response");
            }
        });

        let req = http::Request::builder()
            .uri("/api/v1/namespaces")
            .body(Vec::new())
            .unwrap();
        let err = client
            .request_text(req)
            .await
            .expect_err("503 response should fail");
        assert!(
            matches!(err, kube::Error::Api(ref status) if status.code == 503),
            "expected HTTP 503 Api error, got {err:?}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
        server.abort();

        assert_eq!(
            hits.load(Ordering::SeqCst),
            1,
            "bound forwarded client must not retry 503 after bearer is cleared"
        );

        // Retry-enabled control: the same 503 exchange with default_retry=true
        // produces a second request.
        let control_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind ctrl");
        let control_addr = control_listener.local_addr().expect("ctrl addr");
        let control_hits = Arc::new(AtomicUsize::new(0));
        let control_hits_srv = Arc::clone(&control_hits);
        let control_server = tokio::spawn(async move {
            while let Ok((mut socket, _)) = control_listener.accept().await {
                let attempt = control_hits_srv.fetch_add(1, Ordering::SeqCst) + 1;
                let mut received = Vec::new();
                let mut buf = [0u8; 4096];
                while !received.windows(4).any(|window| window == b"\r\n\r\n") {
                    let read = socket.read(&mut buf).await.expect("read ctrl request");
                    if read == 0 {
                        break;
                    }
                    received.extend_from_slice(&buf[..read]);
                }
                let response = if attempt == 1 {
                    let body = r#"{"kind":"Status","apiVersion":"v1","status":"Failure","message":"unavailable","code":503}"#;
                    format!(
                        "HTTP/1.1 503 Service Unavailable\r\nretry-after: 0\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                        body.len()
                    )
                } else {
                    let body = r#"{"ok":true}"#;
                    format!(
                        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                        body.len()
                    )
                };
                socket
                    .write_all(response.as_bytes())
                    .await
                    .expect("write ctrl response");
            }
        });
        let mut control_config = Config::new(format!("http://{control_addr}").parse().unwrap());
        control_config.default_retry = true;
        let control_client = ClientBuilder::try_from(control_config)
            .expect("control builder")
            .build();
        let ctrl_req = http::Request::builder()
            .uri("/api/v1/namespaces")
            .body(Vec::new())
            .unwrap();
        let body = tokio::time::timeout(
            Duration::from_secs(5),
            control_client.request_text(ctrl_req),
        )
        .await
        .expect("control retry timed out")
        .expect("control should retry 503 and succeed");
        assert!(body.contains("ok"));
        control_server.abort();
        assert_eq!(control_hits.load(Ordering::SeqCst), 2);

        let _ = std::fs::remove_file(&kc_path);
    }
}
