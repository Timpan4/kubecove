//! Whose state each declared command uses (ADR 0023).
//!
//! Every entry of [`crate::DECLARED_COMMANDS`] belongs to exactly one group here, so a new
//! command needs an ownership decision before the tests pass. State that a command receives as
//! a host parameter comes from the contract itself; a group names only the state its handlers
//! reach without declaring it. The table is backend documentation with a test: it grants
//! nothing, is not serialized and never reaches a client.

use crate::command_contract;
use CommandOwner::{Operator, Session, User};
use UndeclaredState::{KubeconfigSettings, SchemaCache, SecureStore, SessionScope};

/// Who owns the state a command reads or changes. The cluster itself is not state here:
/// Kubernetes RBAC decides what the credentials in [`CommandGroup::credentials`] may do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandOwner {
    /// Shared by every user. On a server only its operator may change it.
    Operator,
    /// Belongs to one verified identity and outlives its client sessions.
    User,
    /// Belongs to one client session and ends with it.
    Session,
}

/// What a command's handler can use to authenticate, directly or through a store.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CredentialReach {
    None,
    /// Resolves the session's `ClusterAccess`: kubeconfig credentials, or the signed-in user's
    /// forwarded token.
    Cluster,
    /// `ClusterAccess` and the secure store that holds remembered Argo CD credentials and
    /// persisted operation reviews.
    ClusterAndSecureStore,
    /// Only the secure store.
    SecureStore,
    /// Uses a connection that an earlier command authenticated.
    OpenConnection,
    /// The server's own Kubernetes account, only for objects of the session's verified user.
    ServerAccount,
    /// The local desktop user's own server sign-in or MCP token. Never on a server.
    DesktopSecret,
}

/// State a handler reaches without a host parameter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UndeclaredState {
    /// The session's client caches, bearer slot, source policy and diagnostics.
    SessionScope,
    /// The operator's kubeconfig source settings, cached for the whole process.
    KubeconfigSettings,
    /// The process-wide secure store, namespaced by the session's verified identity.
    SecureStore,
    /// The host's kubeconform schema cache. It holds public schemas only.
    SchemaCache,
}

/// Commands that share one ownership decision.
#[derive(Debug)]
pub struct CommandGroup {
    pub owner: CommandOwner,
    pub credentials: CredentialReach,
    pub undeclared_state: &'static [UndeclaredState],
    /// Whether running the command in another user's scope would show that user's data, use
    /// their credentials or change their state.
    pub wrong_scope_crosses_users: bool,
    pub commands: &'static [&'static str],
}

pub const COMMAND_OWNERSHIP: &[CommandGroup] = &[
    // Finite reads, previews and guarded writes with the session's cluster credentials.
    CommandGroup {
        owner: Session,
        credentials: CredentialReach::Cluster,
        undeclared_state: &[SessionScope, KubeconfigSettings],
        wrong_scope_crosses_users: true,
        commands: &[
            "list_kube_contexts",
            "list_namespaces",
            "list_resource_kinds",
            "list_present_custom_resource_kinds",
            "list_resources",
            "list_deployment_revisions",
            "list_stateful_set_revisions",
            "get_request_path",
            "list_dynamic_resources",
            "list_resource_scope",
            "list_resource_topology",
            "list_resource_metrics",
            "get_gateway_inspection",
            "list_workspace_events",
            "list_resource_events",
            "get_resource_yaml",
            "reveal_secret_data_value",
            "get_resource_details",
            "get_resource_compare_side",
            "get_rollout_diagnosis",
            "get_storage_diagnosis",
            "get_workload_diagnosis",
            "get_dynamic_resource_details",
            "prepare_yaml_apply",
            "apply_yaml",
            "get_resource_action_state",
            "preview_resource_action",
            "execute_resource_action",
            "preview_plan",
            "start_plan",
            "resolve_manifest_owner",
            "compare_manifest_with_live",
            "get_helm_operation_state",
            "preview_helm_operation",
            "start_helm_operation",
            "detect_argocd",
            "list_argocd_applications",
            "get_argocd_application_details",
            "list_argocd_appsets",
            "list_argocd_appprojects",
            "get_argocd_appset_details",
            "get_argocd_appproject_details",
            "discover_argo_servers",
            "preview_argo_tunnel_target",
            "get_argo_application_inspector",
            "get_argo_resource_comparison",
            "detect_flux",
            "list_flux_resources",
            "get_flux_resource_details",
            "get_delivery_trace",
            "get_recovery_snapshot",
            "get_recovery_report",
            "get_gitops_controller_health",
            "get_fleet_context",
            "get_fleet_api_compatibility",
            "get_gitops_shared_failures",
            "get_argo_admin_inventory",
            "get_flux_admin_inventory",
            "preview_gitops_administration",
            "export_flux_administration",
            "get_flux_automation_trace",
            "get_flux_operation_state",
            "preview_flux_operation",
            "execute_flux_operation",
            "get_debug_container_state",
            "preview_debug_container",
            "execute_debug_container",
            "get_debug_container_status",
            "get_gitops_definition",
            "preview_gitops_definition",
            "review_gitops_definition",
            "get_resource_profile",
            "preview_resource_profile",
            "get_source_consumers",
            "list_helm_releases",
            "get_helm_release_details",
            "get_helm_release_reconciliation",
            "list_incident_cockpit",
            "list_rbac_inspection",
            "review_rbac_access",
            "get_my_account",
            "list_kubecove_users",
            "update_kubecove_user",
            "get_access_explanation",
            "get_capacity_chain",
            "list_container_files",
            "review_container_transfer",
        ],
    },
    // Saved workspaces belong to the person and outlive every session (ADR 0056).
    CommandGroup {
        owner: User,
        credentials: CredentialReach::ServerAccount,
        undeclared_state: &[],
        wrong_scope_crosses_users: true,
        commands: &[
            "list_my_workspaces",
            "save_my_workspace",
            "delete_my_workspace",
        ],
    },
    // Live work that starts with the session's cluster credentials.
    CommandGroup {
        owner: Session,
        credentials: CredentialReach::Cluster,
        undeclared_state: &[SessionScope, KubeconfigSettings],
        wrong_scope_crosses_users: true,
        commands: &[
            "start_resource_watch",
            "start_resource_event_watch",
            "start_pod_log_stream",
            "start_aggregated_log_stream",
            "start_pod_port_forward",
            "start_pod_exec_session",
            "start_debug_attach_session",
        ],
    },
    // Resolves the source for its key, and drops cached rows without contacting the cluster.
    CommandGroup {
        owner: Session,
        credentials: CredentialReach::None,
        undeclared_state: &[SessionScope, KubeconfigSettings],
        wrong_scope_crosses_users: true,
        commands: &["refresh_resource_cache"],
    },
    // Input to live work that is already authenticated. Its IDs are guessable counters, so only
    // the session's own registry keeps another user out.
    CommandGroup {
        owner: Session,
        credentials: CredentialReach::OpenConnection,
        undeclared_state: &[],
        wrong_scope_crosses_users: true,
        commands: &[
            "select_log_sources",
            "write_pod_exec_stdin",
            "resize_pod_exec_terminal",
        ],
    },
    // Listing and stopping the session's own work.
    CommandGroup {
        owner: Session,
        credentials: CredentialReach::None,
        undeclared_state: &[],
        wrong_scope_crosses_users: true,
        commands: &[
            "get_plan_run",
            "list_plan_runs",
            "stop_plan_run",
            "get_helm_operation_run",
            "list_helm_operation_runs",
            "stop_helm_operation_run",
            "list_helm_chart_sources",
            "remove_helm_chart_source",
            "load_helm_chart_file",
            "stop_stream",
            "stop_port_forward",
            "list_port_forwards",
            "stop_pod_exec_session",
            "list_pod_exec_sessions",
            "get_container_transfer",
            "cancel_container_transfer",
            "stop_live_sessions_outside_scope",
            "get_argo_connection_status",
            "disconnect_argo_server",
            "cancel_backend_requests",
        ],
    },
    // Uses the chart sources the user approved, with registry credentials the session holds.
    CommandGroup {
        owner: Session,
        credentials: CredentialReach::OpenConnection,
        undeclared_state: &[],
        wrong_scope_crosses_users: true,
        commands: &[
            "approve_helm_chart_source",
            "search_helm_charts",
            "list_helm_chart_versions",
            "fetch_helm_chart",
        ],
    },
    // Rotates the client generation and records diagnostics, both held by the session scope.
    CommandGroup {
        owner: Session,
        credentials: CredentialReach::None,
        undeclared_state: &[SessionScope],
        wrong_scope_crosses_users: true,
        commands: &[
            "cancel_workspace_requests",
            "set_backend_diagnostics_enabled",
            "get_backend_diagnostics",
            "clear_backend_diagnostics",
        ],
    },
    CommandGroup {
        owner: Session,
        credentials: CredentialReach::None,
        undeclared_state: &[],
        wrong_scope_crosses_users: true,
        commands: &["get_backend_cache_diagnostics"],
    },
    // Remembered Argo CD credentials and stored reviews outlive the session. The open
    // connection in `ArgoConnectionStore` stays session state.
    CommandGroup {
        owner: User,
        credentials: CredentialReach::ClusterAndSecureStore,
        undeclared_state: &[SessionScope, KubeconfigSettings, SecureStore],
        wrong_scope_crosses_users: true,
        commands: &[
            "connect_argo_server",
            "preflight_argo_operation",
            "run_argo_operation",
        ],
    },
    // On a server, a user's providers are session state without a credential, and the operator's own
    // are read-only. Only the desktop reaches the secure store here (ADR 0052).
    CommandGroup {
        owner: Session,
        credentials: CredentialReach::ClusterAndSecureStore,
        undeclared_state: &[SessionScope, KubeconfigSettings, SecureStore],
        wrong_scope_crosses_users: true,
        commands: &[
            "list_external_providers",
            "save_external_provider",
            "remove_external_provider",
            "check_external_provider",
            "get_metric_history",
            "get_cost_allocation",
        ],
    },
    CommandGroup {
        owner: User,
        credentials: CredentialReach::SecureStore,
        undeclared_state: &[SessionScope, SecureStore],
        wrong_scope_crosses_users: true,
        commands: &["forget_argo_credential"],
    },
    // Shared source registration. A server session may read it and is refused every change.
    CommandGroup {
        owner: Operator,
        credentials: CredentialReach::None,
        undeclared_state: &[SessionScope, KubeconfigSettings],
        wrong_scope_crosses_users: false,
        commands: &[
            "get_kubeconfig_sources",
            "set_kubeconfig_env_var",
            "set_show_kubeconfig_source_labels",
            "add_kubeconfig_paths",
            "remove_kubeconfig_path",
            "reorder_kubeconfig_paths",
        ],
    },
    // Runs on submitted text and the host's tools.
    CommandGroup {
        owner: Operator,
        credentials: CredentialReach::None,
        undeclared_state: &[SchemaCache],
        wrong_scope_crosses_users: false,
        commands: &[
            "lint_kubernetes_yaml",
            "inspect_manifest_project",
            "compare_manifest_entries",
        ],
    },
    // Bundled data, the same for every user.
    CommandGroup {
        owner: Operator,
        credentials: CredentialReach::None,
        undeclared_state: &[],
        wrong_scope_crosses_users: false,
        commands: &["list_resource_profiles"],
    },
    // Process totals for the host, not per user.
    CommandGroup {
        owner: Operator,
        credentials: CredentialReach::None,
        undeclared_state: &[],
        wrong_scope_crosses_users: false,
        commands: &["get_app_usage_metrics", "list_gitops_definition_templates"],
    },
    // The commands below are desktop only: one local user, and never served over HTTP.
    CommandGroup {
        owner: Session,
        credentials: CredentialReach::None,
        undeclared_state: &[],
        wrong_scope_crosses_users: false,
        commands: &[
            "pick_kubeconfig_paths",
            "save_workspace_export_json",
            "pick_workspace_import_json",
            "remote_connection_status",
            "remote_cancel_sign_in",
            "remote_sign_in_link",
        ],
    },
    CommandGroup {
        owner: Session,
        credentials: CredentialReach::OpenConnection,
        undeclared_state: &[],
        wrong_scope_crosses_users: false,
        commands: &[
            "remote_disconnect",
            "remote_invoke",
            "remote_subscribe_channel",
            "remote_unsubscribe_channel",
        ],
    },
    // The sign-in is held in native credential storage for later connections (ADR 0031).
    CommandGroup {
        owner: User,
        credentials: CredentialReach::DesktopSecret,
        undeclared_state: &[],
        wrong_scope_crosses_users: false,
        commands: &[
            "remote_connect",
            "remote_sign_in",
            "remote_start_new_session",
            "remote_sign_out",
            "remote_sign_out_everywhere",
        ],
    },
    CommandGroup {
        owner: Operator,
        credentials: CredentialReach::DesktopSecret,
        undeclared_state: &[],
        wrong_scope_crosses_users: false,
        commands: &[
            "set_mcp_settings",
            "reload_mcp_settings",
            "reveal_mcp_token",
            "rotate_mcp_token",
        ],
    },
    CommandGroup {
        owner: Operator,
        credentials: CredentialReach::None,
        undeclared_state: &[],
        wrong_scope_crosses_users: false,
        commands: &["get_mcp_status"],
    },
];

macro_rules! host_state {
    (State<$state:ty>) => {
        stringify!($state)
    };
    (Channel) => {
        "Channel"
    };
    (App) => {
        "App"
    };
}

macro_rules! declared_host_state {
    ($(
        $transport:ident $mode:ident fn $name:ident($($key:ident: $ty:ty),* $(,)?)
            $(with $($host:ident $(<$state:ty>)?),+)?;
    )*) => {
        const DECLARED_HOST_STATE: &[(&str, &[&str])] = &[$(
            (stringify!($name), &[$($(host_state!($host $(<$state>)?)),+)?]),
        )*];
    };
}

command_contract!(declared_host_state);

/// The ownership decision for `command`, or `None` for a name the contract does not declare.
pub fn command_group(command: &str) -> Option<&'static CommandGroup> {
    COMMAND_OWNERSHIP
        .iter()
        .find(|group| group.commands.contains(&command))
}

/// The registries the contract hands to `command`, by type name.
pub fn declared_host_state(command: &str) -> &'static [&'static str] {
    DECLARED_HOST_STATE
        .iter()
        .find(|(name, _)| *name == command)
        .map_or(&[], |(_, state)| *state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CommandTransport, DECLARED_COMMANDS};
    use std::collections::BTreeSet;

    /// Host state that every session has its own instance of.
    const SESSION_REGISTRIES: &[&str] = &[
        "ClusterLiveStore",
        "BackendCancellationRegistry",
        "StreamRegistry",
        "PortForwardRegistry",
        "PodExecRegistry",
        "ResourceActionReviewStore",
        "FluxOperationReviewStore",
        "DebugContainerReviewStore",
        "PlanReviewStore",
        "PlanRunRegistry",
        "ExternalProviderStore",
        "ContainerTransferReviewStore",
        "ContainerTransferRegistry",
        "HelmOperationReviewStore",
        "HelmRunRegistry",
        "HelmChartStore",
        "ArgoConnectionStore",
        "AccountStore",
        "Channel",
    ];
    /// Host state that holds no user's data, or that no server has.
    const SHARED_STATE: &[&str] = &["AppUsageMonitor", "App", "RemoteConnectionStore", "McpHost"];

    #[test]
    fn every_declared_command_has_exactly_one_owner() {
        let declared: BTreeSet<_> = DECLARED_COMMANDS
            .iter()
            .map(|command| command.name)
            .collect();
        let mut owned = BTreeSet::new();
        for name in COMMAND_OWNERSHIP.iter().flat_map(|group| group.commands) {
            assert!(owned.insert(*name), "{name} has two owners");
        }
        let undecided: Vec<_> = declared.difference(&owned).collect();
        assert!(
            undecided.is_empty(),
            "decide who owns {undecided:?} in COMMAND_OWNERSHIP (ADR 0023)"
        );
        let removed: Vec<_> = owned.difference(&declared).collect();
        assert!(removed.is_empty(), "no longer declared: {removed:?}");
    }

    // Failure mode: a command gains a per-session registry, or a new kind of host state
    // appears, while the table still says that a wrong scope is harmless.
    #[test]
    fn commands_with_session_state_or_credentials_are_marked_as_crossing_users() {
        for command in DECLARED_COMMANDS {
            let group = command_group(command.name).expect("owned command");
            let host_state = declared_host_state(command.name);
            for state in host_state {
                assert!(
                    SESSION_REGISTRIES.contains(state) || SHARED_STATE.contains(state),
                    "{}: decide whether {state} is per session or shared",
                    command.name
                );
            }
            if command.transport == CommandTransport::DesktopOnly {
                assert!(!group.wrong_scope_crosses_users, "{}", command.name);
                continue;
            }
            assert_ne!(
                group.credentials,
                CredentialReach::DesktopSecret,
                "{} is served over HTTP",
                command.name
            );
            let isolated = group.owner != Operator
                || group.credentials != CredentialReach::None
                || host_state
                    .iter()
                    .any(|state| SESSION_REGISTRIES.contains(state));
            assert_eq!(
                group.wrong_scope_crosses_users, isolated,
                "{}",
                command.name
            );
        }
    }

    // A command that takes a kubeconfig selector always resolves the session's source.
    #[test]
    fn commands_with_a_source_selector_use_the_session_scope() {
        for command in DECLARED_COMMANDS {
            if command.arguments.contains(&"kubeconfigEnvVar") {
                let group = command_group(command.name).expect("owned command");
                for state in [SessionScope, KubeconfigSettings] {
                    assert!(
                        group.undeclared_state.contains(&state),
                        "{}: {state:?}",
                        command.name
                    );
                }
            }
        }
    }
}
