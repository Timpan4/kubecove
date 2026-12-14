//! The Port Forward Lifecycle. It binds each forward's loopback listener,
//! relays the connections it accepts, lists the forward, and stops it on
//! request, outside the workspace scope, or when its host session ends.
//! Kubernetes forwards and desktop tunnels supply only how one accepted
//! connection is relayed.

use crate::commands::LiveSessionScope;
use crate::models::AppErrorKind;
use crate::models::{AppError, PortForwardSessionStatus, PortForwardSessionSummary};
use crate::runtime::JoinHandle;
use chrono::Utc;
use std::{
    collections::BTreeMap,
    future::Future,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};
use tokio::net::{TcpListener, TcpStream};

use super::{
    relay::{RelayEvent, bind_loopback, spawn_relay},
    target::PortForwardTarget,
};

pub(super) const LOCAL_ADDRESS: &str = "127.0.0.1";

/// A forward's bound loopback listener, before it relays connections.
pub struct ForwardListener {
    listener: TcpListener,
    local_port: u16,
}

impl ForwardListener {
    pub fn local_port(&self) -> u16 {
        self.local_port
    }
}

struct PortForwardSession {
    summary: PortForwardSessionSummary,
    connections: ForwardConnections,
    handle: JoinHandle<()>,
}

#[derive(Default)]
struct PortForwardState {
    sessions: BTreeMap<String, PortForwardSession>,
}

#[derive(Clone, Default)]
pub struct PortForwardRegistry {
    next_id: Arc<AtomicU64>,
    state: Arc<Mutex<PortForwardState>>,
}

impl PortForwardRegistry {
    pub fn next_id(&self) -> String {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed) + 1;
        format!("port-forward-{id}")
    }

    /// Binds a new forward's listener on `127.0.0.1`, on the requested port or
    /// on a free one.
    pub async fn bind(&self, local_port: Option<u16>) -> Result<ForwardListener, AppError> {
        if let Some(local_port) = local_port {
            self.ensure_unforwarded(local_port)?;
        }
        let (listener, local_port) = bind_loopback(local_port).await.map_err(|err| {
            AppError::new(
                format!("local port unavailable: {err}"),
                AppErrorKind::LiveSessionTargetUnavailable,
            )
            .with_source(err)
        })?;
        self.ensure_unforwarded(local_port)?;
        Ok(ForwardListener {
            listener,
            local_port,
        })
    }

    /// Relays the connections `listener` accepts through `relay_connection`
    /// and lists the forward under `id` until it stops.
    pub fn start<C, F>(
        &self,
        id: String,
        target: &PortForwardTarget,
        listener: ForwardListener,
        relay_connection: C,
    ) -> Result<PortForwardSessionSummary, AppError>
    where
        C: Fn(TcpStream) -> F + Send + 'static,
        F: Future<Output = Result<(), AppError>> + Send + 'static,
    {
        let summary = session_summary(id.clone(), target, listener.local_port);
        let mut state = self.state.lock().expect("port-forward registry lock");
        let conflict = if state.sessions.contains_key(&summary.id) {
            Some(format!("port-forward {} is already running", summary.id))
        } else if is_forwarded(&state, summary.local_port) {
            Some(format!(
                "local port {} is already forwarded",
                summary.local_port
            ))
        } else {
            None
        };
        if let Some(message) = conflict {
            return Err(AppError::new(
                message,
                AppErrorKind::LiveSessionTargetUnavailable,
            ));
        }
        // Admit before spawning so a rejected session never accepts a connection.
        let handle = spawn_relay(listener.listener, relay_connection, self.relay_events(id));
        state.sessions.insert(
            summary.id.clone(),
            PortForwardSession {
                summary: summary.clone(),
                connections: ForwardConnections::default(),
                handle,
            },
        );
        Ok(summary)
    }

    pub fn list(&self) -> Vec<PortForwardSessionSummary> {
        self.state
            .lock()
            .expect("port-forward registry lock")
            .sessions
            .values()
            .map(|session| session.summary.clone())
            .collect()
    }

    pub fn stop(&self, session_id: &str) -> bool {
        let session = self
            .state
            .lock()
            .expect("port-forward registry lock")
            .sessions
            .remove(session_id);
        let Some(session) = session else {
            return false;
        };
        session.handle.abort();
        true
    }

    pub fn stop_outside_scope(&self, scope: &LiveSessionScope) -> Vec<String> {
        self.stop_where(|summary| {
            !scope.contains(
                &summary.cluster_context,
                summary.kubeconfig_source_key.as_deref(),
            )
        })
    }

    /// Stop all listeners when their host session expires.
    pub fn stop_all(&self) -> Vec<String> {
        self.stop_where(|_| true)
    }

    /// Updates a listed forward; a forward that was already removed is left alone.
    fn update_session(&self, session_id: &str, update: impl FnOnce(&mut PortForwardSession)) {
        if let Some(session) = self
            .state
            .lock()
            .expect("port-forward registry lock")
            .sessions
            .get_mut(session_id)
        {
            update(session);
        }
    }

    pub(super) fn report(&self, session_id: &str, event: ForwardEvent) {
        self.update_session(session_id, |session| {
            apply_forward_event(&mut session.summary, &mut session.connections, event);
        });
    }

    pub(super) fn mark_resolved_target(&self, session_id: &str, target: &PortForwardTarget) {
        self.update_session(session_id, |session| {
            let summary = &mut session.summary;
            summary.pod_name.clone_from(&target.pod_name);
            summary.resolved_pod_name.clone_from(&target.pod_name);
            summary.resolved_pod_port = target.pod_port;
        });
    }

    /// Reports a forward's relay events in its listed status.
    fn relay_events(&self, session_id: String) -> impl FnMut(RelayEvent) + Send + 'static + use<> {
        let registry = self.clone();
        move |event| {
            let event = match event {
                RelayEvent::AcceptRetry { attempt, error } => {
                    ForwardEvent::AcceptRetry(format!("accept retry {attempt}: {error}"))
                }
                RelayEvent::AcceptFailed(error) => ForwardEvent::AcceptFailed(error.to_string()),
                RelayEvent::ConnectionClosed { idle } => ForwardEvent::Closed { idle },
                RelayEvent::ConnectionFailed { error, idle } => ForwardEvent::Failed {
                    message: error.message,
                    idle,
                },
                RelayEvent::ConnectionPanicked { error, idle } => ForwardEvent::Failed {
                    message: error.to_string(),
                    idle,
                },
            };
            registry.report(&session_id, event);
        }
    }

    fn ensure_unforwarded(&self, local_port: u16) -> Result<(), AppError> {
        if is_forwarded(
            &self.state.lock().expect("port-forward registry lock"),
            local_port,
        ) {
            return Err(AppError::new(
                format!("local port {local_port} is already forwarded"),
                AppErrorKind::LiveSessionTargetUnavailable,
            ));
        }
        Ok(())
    }

    fn stop_where(&self, mut stop: impl FnMut(&PortForwardSessionSummary) -> bool) -> Vec<String> {
        let stopped = self
            .state
            .lock()
            .expect("port-forward registry lock")
            .sessions
            .extract_if(.., |_, session| stop(&session.summary))
            .collect::<Vec<_>>();
        stopped
            .into_iter()
            .map(|(id, session)| {
                session.handle.abort();
                id
            })
            .collect()
    }
}

/// How many of a forward's open connections are resolving their target Pod
/// and how many relay data.
#[derive(Default)]
pub(super) struct ForwardConnections {
    resolving: u32,
    relaying: u32,
}

#[derive(Clone, Copy)]
pub(super) enum ConnectionPhase {
    Resolving,
    Relaying,
}

/// What a forward's listener or one of its connections reports.
pub(super) enum ForwardEvent {
    /// A connection was accepted and is resolving its target Pod.
    Resolving,
    Resolved,
    /// A connection's task ended. It reports this before the relay sees the
    /// task finish and reports `Closed` or `Failed`.
    Ended(ConnectionPhase),
    /// `idle` is true when the relay has no other connection task open.
    Closed {
        idle: bool,
    },
    Failed {
        message: String,
        idle: bool,
    },
    AcceptRetry(String),
    /// The listener gave up accepting; the forward is dead until restarted.
    AcceptFailed(String),
}

/// Applies one report to a forward's listed state. The status describes every
/// open connection: any relaying connection makes the forward connected, and
/// otherwise a resolving one makes it reconnecting. The relay's `idle` flag
/// counts every connection task, so it resets the counts when it is true.
pub(super) fn apply_forward_event(
    summary: &mut PortForwardSessionSummary,
    connections: &mut ForwardConnections,
    event: ForwardEvent,
) {
    use PortForwardSessionStatus as Status;
    if summary.status == Status::Stopped {
        return;
    }
    match event {
        ForwardEvent::Resolving => {
            connections.resolving += 1;
            if connections.relaying == 0 {
                summary.last_error = None;
            }
        }
        ForwardEvent::Resolved => {
            connections.resolving = connections.resolving.saturating_sub(1);
            connections.relaying += 1;
            summary.last_error = None;
        }
        ForwardEvent::Ended(ConnectionPhase::Relaying) => {
            connections.relaying = connections.relaying.saturating_sub(1);
        }
        ForwardEvent::Ended(ConnectionPhase::Resolving) => {
            connections.resolving = connections.resolving.saturating_sub(1);
        }
        ForwardEvent::Closed { idle } => {
            if idle {
                *connections = ForwardConnections::default();
                summary.status = Status::Listening;
                summary.last_error = None;
                return;
            }
        }
        ForwardEvent::Failed { message, idle } => {
            summary.last_error = Some(message);
            if idle {
                *connections = ForwardConnections::default();
                summary.status = Status::Error;
                return;
            }
        }
        ForwardEvent::AcceptRetry(message) => {
            summary.last_error = Some(message);
            return;
        }
        ForwardEvent::AcceptFailed(message) => {
            summary.status = Status::Stopped;
            summary.last_error = Some(message);
            return;
        }
    }
    if connections.relaying > 0 {
        summary.status = Status::Connected;
    } else if connections.resolving > 0 {
        summary.status = Status::Reconnecting;
    }
}

fn is_forwarded(state: &PortForwardState, local_port: u16) -> bool {
    state
        .sessions
        .values()
        .any(|session| session.summary.local_port == local_port)
}

pub(super) fn session_summary(
    id: String,
    target: &PortForwardTarget,
    local_port: u16,
) -> PortForwardSessionSummary {
    let request = &target.request;
    PortForwardSessionSummary {
        id,
        cluster_context: request.cluster_context.clone(),
        kubeconfig_env_var: request.kubeconfig_env_var.clone(),
        kubeconfig_source_key: request.kubeconfig_source_key.clone(),
        kubeconfig_source_label: request.kubeconfig_source_label.clone(),
        namespace: request.namespace.clone(),
        target_kind: request.target_kind.as_str().to_string(),
        target_name: request.target_name.clone(),
        pod_name: target.pod_name.clone(),
        remote_port: request.remote_port,
        resolved_pod_name: target.pod_name.clone(),
        resolved_pod_port: target.pod_port,
        local_port,
        local_address: LOCAL_ADDRESS.to_string(),
        browser_scheme: request.browser_scheme,
        local_url: format!(
            "{}://{LOCAL_ADDRESS}:{local_port}",
            request
                .browser_scheme
                .map_or("http", |scheme| scheme.as_str())
        ),
        status: PortForwardSessionStatus::Listening,
        started_at: Utc::now().to_rfc3339(),
        last_error: None,
    }
}
