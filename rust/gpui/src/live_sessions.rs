//! Live-session read model, ported from
//! `src/features/live-sessions/liveSessionReadModel.ts` and `helpers.ts`.

use kubecove_lib::models::{
    AppError, AppErrorKind, PodExecSessionStatus, PodExecSessionSummary, PortForwardRequest,
    PortForwardScheme, PortForwardSessionStatus, PortForwardSessionSummary,
};

/// Cleanup must see both inventories, while a saved forward only needs listeners.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SessionRead {
    Complete,
    Display,
    Forwards,
}

impl SessionRead {
    pub async fn inventory(
        self,
        source_key: Option<String>,
        show_source_labels: bool,
        forwards: Result<Vec<PortForwardSessionSummary>, AppError>,
        exec: impl Future<Output = Result<Vec<PodExecSessionSummary>, AppError>>,
    ) -> Result<LiveSessions, AppError> {
        let (port_forwards, forward_error) = self.rows(forwards)?;
        let (exec_sessions, exec_error) = if self == Self::Forwards {
            (Vec::new(), None)
        } else {
            self.rows(exec.await)?
        };
        Ok(LiveSessions {
            forward_error,
            port_forwards,
            exec_sessions,
            exec_error,
            source_key,
            show_source_labels,
        })
    }

    fn rows<T>(
        self,
        result: Result<Vec<T>, AppError>,
    ) -> Result<(Vec<T>, InventoryError), AppError> {
        match result {
            Ok(rows) => Ok((rows, None)),
            Err(error) if self == Self::Display => {
                Ok((Vec::new(), Some((error.kind, error.message))))
            }
            Err(error) => Err(error),
        }
    }
}

type InventoryError = Option<(AppErrorKind, String)>;

/// The host's sessions and the kubeconfig source they must come from to be
/// shown, like the web's `settings.kubeconfigSourceKey`.
#[derive(PartialEq)]
pub struct LiveSessions {
    pub port_forwards: Vec<PortForwardSessionSummary>,
    pub exec_sessions: Vec<PodExecSessionSummary>,
    pub forward_error: InventoryError,
    pub exec_error: InventoryError,
    pub source_key: Option<String>,
    pub show_source_labels: bool,
}

/// `normalizeKubeconfigEnvVar` in `src/lib/settings.ts`.
fn env_var_name(env_var: Option<&str>) -> &str {
    env_var
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("KUBECONFIG")
}

/// `normalizeKubeconfigSource` in `helpers.ts`.
fn source_filter(source: Option<&str>) -> impl Fn(&str) -> bool + Copy {
    let key =
        source.filter(|s| s.starts_with("kubeconfigSource=") || s.starts_with("kubeconfigEnv="));
    let env = env_var_name(source);
    move |recorded| match key {
        Some(key) => recorded == key,
        None => recorded.strip_prefix("kubeconfigEnv=") == Some(env),
    }
}

impl LiveSessions {
    pub(crate) fn partial(&self) -> bool {
        self.forward_error.is_some() || self.exec_error.is_some()
    }

    /// `buildLiveSessionReadModel`: sessions in any of `contexts`, the
    /// workspace's contexts, from the active source, oldest first.
    pub fn for_contexts(
        &self,
        contexts: &[String],
    ) -> (Vec<&PortForwardSessionSummary>, Vec<&PodExecSessionSummary>) {
        self.for_source(|cluster| contexts.iter().any(|context| context == cluster))
    }

    fn matching(
        &self,
        include: impl Fn(&str) -> bool + Copy,
    ) -> (
        impl Iterator<Item = &PortForwardSessionSummary>,
        impl Iterator<Item = &PodExecSessionSummary>,
    ) {
        // ADR 0003 excludes sessions without a source key.
        let active = source_filter(self.source_key.as_deref());
        let visible =
            move |cluster: &str, key: Option<&str>| key.is_some_and(active) && include(cluster);
        (
            self.port_forwards
                .iter()
                .filter(move |s| visible(&s.cluster_context, s.kubeconfig_source_key.as_deref())),
            self.exec_sessions
                .iter()
                .filter(move |s| visible(&s.cluster_context, s.kubeconfig_source_key.as_deref())),
        )
    }

    pub(crate) fn has_reusable_forward(&self, request: &PortForwardRequest) -> bool {
        self.matching(|cluster| cluster == request.cluster_context)
            .0
            .any(|session| reusable_saved_forward(session) && matches_preset(session, request))
    }

    pub(crate) fn count_for_source(&self, include: impl Fn(&str) -> bool) -> usize {
        let (forwards, exec) = self.matching(&include);
        forwards.count() + exec.count()
    }

    pub fn for_source(
        &self,
        include: impl Fn(&str) -> bool,
    ) -> (Vec<&PortForwardSessionSummary>, Vec<&PodExecSessionSummary>) {
        let (forwards, exec) = self.matching(&include);
        let mut forwards: Vec<_> = forwards.collect();
        let mut exec: Vec<_> = exec.collect();
        forwards.sort_by(|a, b| a.started_at.cmp(&b.started_at));
        exec.sort_by(|a, b| a.started_at.cmp(&b.started_at));
        (forwards, exec)
    }
}

pub(crate) fn reusable_saved_forward(session: &PortForwardSessionSummary) -> bool {
    !matches!(
        session.status,
        PortForwardSessionStatus::Stopped | PortForwardSessionStatus::Error
    )
}

pub fn matches_preset(session: &PortForwardSessionSummary, request: &PortForwardRequest) -> bool {
    session.cluster_context == request.cluster_context
        && Some(&session.target_kind) == request.target_kind.as_ref()
        && Some(&session.target_name) == request.target_name.as_ref()
        && session.namespace == request.namespace
        && i64::from(session.remote_port) == request.remote_port
        && request
            .local_port
            .is_none_or(|p| p == i64::from(session.local_port))
}

/// `portForwardSessionTitle` in `LiveSessionsSurface.svelte`.
pub fn forward_title(session: &PortForwardSessionSummary) -> String {
    format!(
        "{}/{}:{}",
        session.target_kind, session.target_name, session.remote_port
    )
}

/// `portForwardControlName` in `helpers.ts`: names one forward's button. The
/// local URL tells apart forwards that share a target.
pub fn forward_control_name(operation: &str, session: &PortForwardSessionSummary) -> String {
    format!(
        "{operation} {}/{} at {}",
        session.namespace,
        forward_title(session),
        local_url(session)
    )
}

/// `execControlName` in `helpers.ts`: names one exec session's button. The
/// context tells apart Pods that share a name.
pub fn exec_control_name(operation: &str, session: &PodExecSessionSummary) -> String {
    format!(
        "{operation} exec session in {}/Pod/{}, context {}",
        session.namespace, session.pod_name, session.cluster_context
    )
}

/// `portForwardSessionResolution` in `LiveSessionsSurface.svelte`.
pub fn forward_resolution(session: &PortForwardSessionSummary) -> String {
    let pod = format!(
        "{}:{}",
        session.resolved_pod_name, session.resolved_pod_port
    );
    if session.target_kind == "Service" {
        format!("Latest Pod used: {pod} (each connection may use a different ready Pod)")
    } else {
        format!("Pod: {pod}")
    }
}

/// `portForwardLocalUrl` in `helpers.ts`.
pub fn local_url(session: &PortForwardSessionSummary) -> String {
    if session.local_url.is_empty() {
        let scheme = session.browser_scheme.unwrap_or(PortForwardScheme::Http);
        format!(
            "{}://{}:{}",
            scheme.as_str(),
            session.local_address,
            session.local_port
        )
    } else {
        session.local_url.clone()
    }
}

/// The serialized status the web prints, and whether `liveSessionBadgeVariant`
/// marks it destructive.
pub fn forward_status(status: PortForwardSessionStatus) -> (&'static str, bool) {
    match status {
        PortForwardSessionStatus::Listening => ("listening", false),
        PortForwardSessionStatus::Reconnecting => ("reconnecting", false),
        PortForwardSessionStatus::Connected => ("connected", false),
        PortForwardSessionStatus::Error => ("error", true),
        PortForwardSessionStatus::Stopped => ("stopped", true),
    }
}

pub fn exec_status(status: PodExecSessionStatus) -> &'static str {
    match status {
        PodExecSessionStatus::Starting => "starting",
        PodExecSessionStatus::Connecting => "connecting",
        PodExecSessionStatus::Running => "running",
        PodExecSessionStatus::Exited => "exited",
        PodExecSessionStatus::Error => "error",
    }
}

/// What a listed session runs. An attached one joined a shell that already ran.
pub fn exec_activity(session: &PodExecSessionSummary) -> String {
    if session.attach {
        "Attached".to_owned()
    } else {
        exec_command(&session.command)
    }
}

/// `podExecCommandText`: the argv as JSON.
pub fn exec_command(command: &[String]) -> String {
    serde_json::to_string(command).unwrap_or_default()
}
