#[path = "native/areas.rs"]
mod areas;
#[path = "native/argo.rs"]
mod argo;
#[path = "native/argo_gaps.rs"]
mod argo_gaps;
#[path = "native/argo_outcomes.rs"]
mod argo_outcomes;
#[path = "native/argo_recovery.rs"]
mod argo_recovery;
#[cfg(feature = "e2e")]
#[path = "native/automation.rs"]
mod automation;
#[path = "native/crash_log.rs"]
mod crash_log;
#[path = "native/credential_plugin.rs"]
mod credential_plugin;
#[path = "native/default_read_retry.rs"]
mod default_read_retry;
#[path = "native/desktop_runtime.rs"]
mod desktop_runtime;
#[path = "native/detail_tabs.rs"]
mod detail_tabs;
#[path = "native/e2e_interlock.rs"]
mod e2e_interlock;
#[path = "native/exec_context_menu.rs"]
mod exec_context_menu;
#[path = "native/exec_edge_drag.rs"]
mod exec_edge_drag;
#[path = "native/flux_automation.rs"]
mod flux_automation;
#[path = "native/flux_operations.rs"]
mod flux_operations;
#[path = "native/inspection.rs"]
mod inspection;
#[path = "native/interaction.rs"]
mod interaction;
#[path = "native/kind_selection.rs"]
mod kind_selection;
#[path = "native/live_data.rs"]
mod live_data;
#[path = "native/live_motion.rs"]
mod live_motion;
#[path = "native/loading_motion.rs"]
mod loading_motion;
#[path = "native/map_live.rs"]
mod map_live;
#[path = "native/map_motion.rs"]
mod map_motion;
#[path = "native/motion.rs"]
mod motion;
#[path = "native/named_views.rs"]
mod named_views;
#[path = "native/namespace_reads.rs"]
mod namespace_reads;
#[path = "native/overlay_motion.rs"]
mod overlay_motion;
#[path = "native/overview.rs"]
mod overview;
#[path = "native/page_reads.rs"]
mod page_reads;
#[path = "native/preferences.rs"]
mod preferences;
#[path = "native/preferences_migration.rs"]
mod preferences_migration;
#[path = "native/presentation.rs"]
mod presentation;
#[path = "native/read_retry.rs"]
mod read_retry;
#[path = "native/remote_account.rs"]
mod remote_account;
#[path = "native/remote_connections.rs"]
mod remote_connections;
#[path = "native/scope_load.rs"]
mod scope_load;
#[path = "native/scratch.rs"]
mod scratch;
#[path = "native/session_controls.rs"]
mod session_controls;
#[path = "native/settings_integrations.rs"]
mod settings_integrations;
#[path = "native/shell.rs"]
mod shell;
#[path = "native/sidebar_focus.rs"]
mod sidebar_focus;
#[path = "native/source_refresh.rs"]
mod source_refresh;
#[path = "native/tab_order.rs"]
mod tab_order;
#[path = "native/tauri_migration.rs"]
mod tauri_migration;
#[path = "native/tauri_migration_lifecycle.rs"]
mod tauri_migration_lifecycle;
#[path = "native/updates.rs"]
mod updates;
#[path = "native/watch_burst.rs"]
mod watch_burst;
#[path = "native/window.rs"]
mod window;
#[path = "native/workspace_events.rs"]
mod workspace_events;
#[path = "native/workspaces.rs"]
mod workspaces;

use gpui_kit::test::TestWindowExt;
use gpui_kit::{AppContext, Bounds, TestAppContext, WindowBounds, WindowOptions, px, size};
use kubecove_gpui::{
    Inspector,
    backend::{
        Backend, KubeconfigSourcesSummary, LiveSessions, LogStream, LogTarget, Read, Scope,
        ScopeResult,
    },
    gitops::GitOpsInventory,
};
use kubecove_lib::models::{
    AppError, AppErrorKind, ArgoApplicationInspector, ArgoApplicationRef, ClusterContext,
    ClusterOperationResult, DeploymentRevision, HelmReleaseDetails, HelmReleaseList,
    HelmReleaseReconciliation, HelmReleaseSummary, IncidentCockpitSummary,
    KubernetesYamlLintResult, NamespaceSummary, RbacAccessReviewRequest, RbacAccessReviewResult,
    RbacInspectionSummary, ResourceActionConfirmation, ResourceActionPreview,
    ResourceActionRequest, ResourceActionState, ResourceActionStateRequest, ResourceDetailsFull,
    ResourceEventSummary, ResourceFields, ResourceSummary, ResourceTopology, YamlApplyPreview,
    YamlApplyRequest, YamlApplyResult, YamlViewMode,
};
use serde_json::json;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use window::{open, refresh};

#[derive(Default)]
struct Controlled {
    shell: shell::ShellControls,
    retry: read_retry::RetryControls,
    default_retry: read_retry::RetryControls,
    pages: page_reads::PageControls,
    argo: argo::ArgoControls,
    secret: adapters::SecretControls,
    sessions: session_controls::SessionControls,
    live: live_data::LiveControls,
    rows: live_motion::RowControls,
    map_live: map_live::MapControls,
    fail: AtomicBool,
    pending: Mutex<Option<tokio::sync::oneshot::Receiver<()>>>,
    detail: detail_tabs::DetailControls,
    flux: flux_automation::FluxControls,
    container_files: areas::container_files::ContainerFileControls,
    flux_operations: flux_operations::FluxOperationControls,
    access_capacity: areas::access_capacity::AccessCapacityControls,
    debug_containers: areas::debug_containers::DebugControls,
    plans: areas::plans::PlanControls,
    external_metrics: areas::external_metrics::ExternalMetricsControls,
    gitops_admin: areas::gitops_admin::AdminControls,
    gitops_definitions: areas::gitops_definitions::DefinitionControls,
    fleet: areas::fleet::FleetControls,
    manifest_projects: areas::manifest_projects::ManifestControls,
    helm_operations: areas::helm_operations::HelmOperationControls,
    workspace: workspaces::WorkspaceControls,
    views: named_views::ViewControls,
    namespaces: namespace_reads::NamespaceControls,
    kubeconfig: source_refresh::KubeconfigControls,
    remote: remote_account::RemoteControls,
}

const YAML: &str = "apiVersion: apps/v1\nkind: Deployment\nmetadata:\n  name: payments-api\n  namespace: payments\n";

fn resource(context: &str) -> ResourceSummary {
    serde_json::from_value(json!({"kind":"Deployment","cluster":context,"name":"payments-api","namespace":"payments","age":"1d"})).unwrap()
}

impl Backend for Controlled {
    fn my_account(&self, _: Option<String>) -> Read<kubecove_lib::models::MyAccount> {
        session_controls::signed_in_account()
    }
    remote_account::controlled!();
    areas::container_files::controlled!();
    flux_operations::controlled!();
    areas::access_capacity::controlled!();
    areas::debug_containers::controlled!();
    areas::plans::controlled!();
    areas::external_metrics::controlled!();
    areas::gitops_admin::controlled!();
    areas::gitops_definitions::controlled!();
    areas::fleet::controlled!();
    areas::manifest_projects::controlled!();
    areas::helm_operations::controlled!();
    fn updates_enabled(&self) -> bool {
        self.shell.unpublished_release.load(Ordering::SeqCst)
    }

    fn check_updates(&self) -> Read<kubecove_gpui::backend::UpdateStatus> {
        use kubecove_gpui::backend::updates::{AvailableUpdate, UpdateStatus};
        let status = if self.shell.checked_updates.swap(true, Ordering::SeqCst) {
            UpdateStatus::Unpublished
        } else {
            UpdateStatus::Available(AvailableUpdate {
                version: "0.16.0".into(),
                ..Default::default()
            })
        };
        let pending = self.shell.update_pending.lock().unwrap().take();
        Box::pin(async move {
            if let Some(pending) = pending {
                let _ = pending.await;
            }
            Ok(status)
        })
    }

    fn load_preferences(&self) -> Result<kubecove_gpui::preferences::Document, AppError> {
        Ok(self.argo.document.lock().unwrap().clone())
    }
    fn save_preferences(
        &self,
        document: kubecove_gpui::preferences::Document,
    ) -> Result<kubecove_gpui::preferences::Document, AppError> {
        let count = self.argo.saves.fetch_add(1, Ordering::SeqCst) + 1;
        if self.argo.fail_save.load(Ordering::SeqCst) == count {
            return Err(AppError::new(
                "Fixture preferences write failed",
                AppErrorKind::ArgoConnection,
            ));
        }
        let document = self.shell.save(document)?;
        *self.argo.document.lock().unwrap() = document.clone();
        Ok(document)
    }
    fn import_workspace(&self) -> Read<Option<String>> {
        self.workspace.import()
    }
    fn disconnect_argo(&self, _: String) -> Read<()> {
        Box::pin(async { Ok(()) })
    }
    fn compare_argo(
        &self,
        request: kubecove_gpui::backend::ArgoInspection,
        resource: kubecove_lib::models::ArgoManagedResource,
    ) -> Read<kubecove_lib::models::ArgoResourceComparison> {
        self.argo.compare(request, resource)
    }
    fn forget_argo(&self, profile: kubecove_lib::models::ArgoConnectionProfile) -> Read<()> {
        if self.argo.forget_fail.load(Ordering::SeqCst) {
            return Box::pin(async {
                Err(AppError::new(
                    "Fixture credential deletion failed",
                    AppErrorKind::ArgoConnection,
                ))
            });
        }
        self.argo.forgotten.lock().unwrap().push(profile.id);
        Box::pin(async { Ok(()) })
    }
    fn discover_argo(
        &self,
        _: kubecove_gpui::backend::ArgoTarget,
    ) -> Read<Vec<kubecove_lib::models::ArgoServerCapability>> {
        self.argo.discover()
    }
    fn preview_argo(
        &self,
        _: kubecove_gpui::backend::ArgoTarget,
    ) -> Read<kubecove_lib::models::ArgoTunnelTargetPreview> {
        self.argo.preview()
    }
    fn preflight_argo(
        &self,
        request: kubecove_lib::models::ArgoOperationRequest,
    ) -> Read<kubecove_lib::models::ArgoOperationPreflight> {
        self.argo.preflight(request)
    }
    fn run_argo(
        &self,
        confirmation: kubecove_lib::models::ArgoOperationConfirmation,
    ) -> Read<kubecove_lib::models::ArgoOperationResult> {
        self.argo.run(confirmation)
    }
    fn connect_argo(
        &self,
        request: kubecove_gpui::backend::ArgoConnect,
    ) -> Read<kubecove_lib::models::ArgoConnectionStatus> {
        self.argo.connect(request)
    }
    fn inspect_argo(
        &self,
        request: kubecove_gpui::backend::ArgoInspection,
    ) -> Read<ArgoApplicationInspector> {
        self.argo.inspect(request)
    }
    fn recovery_snapshot(
        &self,
        context: String,
        target: kubecove_lib::models::RecoveryTarget,
        workload: Option<kubecove_lib::models::DeliveryObjectRef>,
    ) -> Read<kubecove_lib::models::RecoverySnapshot> {
        self.argo.recovery.snapshot(context, target, workload)
    }
    fn recovery_report(
        &self,
        _: String,
        request: kubecove_lib::models::RecoveryRequest,
    ) -> Read<kubecove_lib::models::RecoveryReport> {
        self.argo.recovery.report(request)
    }
    fn reveal_secret(&self, _: ResourceSummary, _: String) -> Read<String> {
        self.secret.reveal()
    }
    fn start_forward(
        &self,
        request: kubecove_lib::models::PortForwardRequest,
    ) -> Read<kubecove_lib::models::PortForwardSessionSummary> {
        self.sessions.forward(request)
    }
    fn stop_forward(&self, id: String) -> Read<bool> {
        self.sessions.stop_forward(id)
    }
    fn stop_exec(&self, _: String) -> Read<bool> {
        Box::pin(async { Ok(true) })
    }
    fn exec(
        &self,
        request: kubecove_lib::models::PodExecSessionRequest,
    ) -> Read<kubecove_gpui::backend::ExecStream> {
        self.sessions.exec(request)
    }
    fn watch(&self, target: kubecove_gpui::backend::WatchTarget) -> Read<LogStream> {
        self.live.open(target)
    }
    fn watch_start_version(
        &self,
        _scope: Scope,
        _key: kubecove_lib::models::WatchResourceKey,
    ) -> Option<Read<String>> {
        self.live.start_version()
    }
    fn contexts(&self, _kubeconfig_source_key: Option<String>) -> Read<Vec<ClusterContext>> {
        self.kubeconfig.contexts(vec![
            ClusterContext {
                name: "mock-dev".into(),
                is_current: true,
            },
            ClusterContext {
                name: "mock-other".into(),
                is_current: false,
            },
        ])
    }
    fn resources(&self, scope: Scope, _: bool) -> Read<ScopeResult> {
        self.live.reads.lock().unwrap().push("list");
        self.default_retry.calls.fetch_add(1, Ordering::SeqCst);
        if let Some(kind) = self.default_retry.errors.lock().unwrap().pop_front() {
            return Box::pin(async move { Err(AppError::new("scripted resource failure", kind)) });
        }
        if let Some(read) = self.namespaces.read(&scope) {
            return read;
        }
        if let Some(read) = self.workspace.read(&scope) {
            return read;
        }
        let fail = self.fail.load(Ordering::SeqCst);
        let pending = self.pending.lock().unwrap().take();
        let pod = self.sessions.enabled.load(Ordering::SeqCst);
        let argo = self.argo.enabled.load(Ordering::SeqCst);
        let secret = self.secret.enabled.load(Ordering::SeqCst);
        let map_rows = self
            .rows
            .read(&scope.context)
            .or_else(|| self.map_live.rows(&scope.context))
            .or_else(|| self.flux.rows(&scope.context))
            .or_else(|| self.flux_operations.rows(&scope.context))
            .or_else(|| self.container_files.rows(&scope.context))
            .or_else(|| self.plans.rows(&scope.context))
            .or_else(|| self.gitops_admin.rows(&scope.context))
            .or_else(|| self.manifest_projects.rows(&scope.context))
            .or_else(|| self.gitops_definitions.rows(&scope.context));
        let versions = self.live.list_versions.clone();
        let returned = self.live.returned_lists.clone();
        Box::pin(async move {
            if let Some(pending) = pending {
                let _ = pending.await;
            }
            let versions = versions.lock().unwrap().clone();
            returned.lock().unwrap().push(versions.clone());
            if fail {
                return Err(AppError::new(
                    "Resource read denied",
                    AppErrorKind::Forbidden,
                ));
            }
            Ok(ScopeResult {
                namespaces: vec![NamespaceSummary {
                    name: "payments".into(),
                    age: "1d".into(),
                    created_at: None,
                }],
                resources: if let Some(rows) = map_rows {
                    rows
                } else if argo {
                    vec![
                        argo::resource(&scope.context, "payments-api"),
                        argo::resource(&scope.context, "other-app"),
                    ]
                } else {
                    vec![if secret {
                        ResourceSummary::from(ResourceFields {
                            kind: "Secret".into(),
                            ..resource(&scope.context).into_fields()
                        })
                    } else if pod {
                        ResourceSummary::from(ResourceFields {
                            kind: "Pod".into(),
                            ..resource(&scope.context).into_fields()
                        })
                    } else {
                        resource(&scope.context)
                    }]
                },
                warnings: vec![],
                versions,
                listed: vec![],
                failed: vec![],
            })
        })
    }
    fn gateway_inspection(
        &self,
        _: ResourceSummary,
    ) -> Read<kubecove_lib::models::GatewayInspection> {
        Box::pin(async { Err(AppError::new("No fixture", AppErrorKind::NotFound)) })
    }
    fn compare_side(
        &self,
        row: ResourceSummary,
    ) -> Read<kubecove_lib::models::ResourceCompareSide> {
        Box::pin(async move {
            let uid = row
                .uid
                .clone()
                .ok_or_else(|| AppError::new("No fixture UID", AppErrorKind::NotFound))?;
            Ok(kubecove_lib::models::ResourceCompareSide {
                cluster: row.cluster.clone(),
                api_version: row.api_version.clone().unwrap_or_default(),
                kind: row.kind.clone(),
                namespace: row.namespace.clone(),
                name: row.name.clone(),
                uid,
                read_at: "2026-06-29T10:00:00Z".into(),
                document: YAML.into(),
            })
        })
    }

    fn event_target(
        &self,
        _context: String,
        _kind: String,
        name: String,
        _namespace: Option<String>,
    ) -> Read<ResourceDetailsFull> {
        self.details(workspace_events::target(&name))
    }

    fn workspace_events(
        &self,
        _context: String,
        _namespace: Option<String>,
    ) -> Read<kubecove_lib::models::WorkspaceEvents> {
        workspace_events::read()
    }
    fn details(&self, summary: ResourceSummary) -> Read<ResourceDetailsFull> {
        if let Some(denied) = self.access_capacity.denied_details() {
            return denied;
        }
        let yaml = if summary.kind == "Secret" {
            adapters::SECRET_YAML
        } else {
            YAML
        };
        let gate = self.detail.details_gate.lock().unwrap().take();
        let summary = self.flux_operations.live(self.flux.live(summary));
        let summary = self.debug_containers.live(summary);
        let status = self.container_files.status();
        Box::pin(async move {
            if let Some(gate) = gate {
                let _ = gate.await;
            }
            Ok(ResourceDetailsFull {
                summary,
                yaml: yaml.into(),
                metadata: json!({"name":"payments-api","namespace":"payments"}),
                status,
                detail_sections: Vec::new(),
                container_ports: Vec::new(),
            })
        })
    }
    fn topology(&self, scope: Scope) -> Read<Arc<ResourceTopology>> {
        self.retry.calls.fetch_add(1, Ordering::SeqCst);
        let error = self.retry.errors.lock().unwrap().pop_front();
        let gate = self.retry.gate.lock().unwrap().take();
        let topology = self.map_live.topology(&scope.context);
        Box::pin(async move {
            if let Some(gate) = gate {
                let _ = gate.await;
            }
            if let Some(kind) = error {
                return Err(AppError::new("scripted topology failure", kind));
            }
            if let Some(topology) = topology {
                return Ok(topology);
            }
            Ok(Arc::new(serde_json::from_value(json!({
                "nodes": [{"id": MAP_NODE, "kind": "Deployment", "name": "payments-api", "namespace": "payments", "status": "Available", "health": "healthy", "selectable": true, "summary": resource(&scope.context)}],
                "edges": [],
                "warnings": [],
            }))
            .unwrap()))
        })
    }
    fn gitops(&self, _: String) -> Read<GitOpsInventory> {
        let inventory = self
            .pages
            .inventory
            .lock()
            .unwrap()
            .clone()
            .unwrap_or_default();
        self.pages
            .read("GitOps", Box::pin(async move { Ok(inventory) }))
    }
    fn kind_resources(
        &self,
        scope: Scope,
        key: kubecove_lib::models::WatchResourceKey,
    ) -> Read<kubecove_gpui::backend::KindRows> {
        let read = (scope.context.clone(), key.resource_kind.kind.clone());
        self.views.kind_reads.lock().unwrap().push(read);
        let read = self.resources(scope, false);
        Box::pin(async move {
            let mut result = read.await?;
            let resource_version = result
                .versions
                .remove(&kubecove_gpui::backend::watch_signature(&key));
            let kind = key.resource_kind.kind;
            result.resources.retain(|row| row.kind == kind);
            Ok(kubecove_gpui::backend::KindRows {
                rows: result.resources,
                resource_version,
            })
        })
    }
    fn resource_kinds(&self, _: String) -> Read<Vec<kubecove_lib::models::DiscoveredResourceKind>> {
        self.views.kinds()
    }
    fn cluster_resources(&self, context: String, _: bool) -> Read<ScopeResult> {
        if let Some(denied) = self.views.denied_nodes(&context) {
            return denied;
        }
        Box::pin(async move {
            let listed = named_views::cluster_lists(&context);
            Ok(ScopeResult {
                namespaces: vec![],
                resources: vec![serde_json::from_value(json!({"kind":"Node","cluster":context,"name":"dev-control-plane","namespace":null,"age":"9d"})).unwrap()],
                warnings: vec![],
                versions: Default::default(),
                listed,
                failed: vec![],
            })
        })
    }
    fn flux_automation(
        &self,
        _: String,
        target: kubecove_lib::models::FluxAutomationTarget,
    ) -> Read<kubecove_lib::models::FluxAutomationTrace> {
        self.flux.trace(target)
    }
    fn delivery_trace(
        &self,
        _: String,
        _: kubecove_lib::models::DeliveryTraceTarget,
    ) -> Read<kubecove_lib::models::DeliveryTrace> {
        self.live.delivery_reads.fetch_add(1, Ordering::SeqCst);
        let trace = self.argo.recovery.trace.lock().unwrap().clone();
        Box::pin(
            async move { trace.ok_or_else(|| AppError::new("No trace", AppErrorKind::Network)) },
        )
    }
    fn events(&self, _: ResourceSummary, _: Option<String>) -> Read<Vec<ResourceEventSummary>> {
        self.live.events()
    }
    fn incidents(&self, cluster: String) -> Read<IncidentCockpitSummary> {
        let item = |kind: &str, name: &str, severity: &str| {
            let status = if kind == "Pod" {
                "CrashLoopBackOff"
            } else {
                "Progressing"
            };
            json!({
                "resource": {"kind": kind, "cluster": cluster, "name": name, "namespace": "payments", "age": "1d", "status": status},
                "severity": severity, "state": "active", "warningEventCount": 0,
                "signals": [{"kind": kind, "label": format!("{name} signal"), "message": "needs attention", "source": "test", "state": "active"}],
            })
        };
        let mut items = vec![
            item("Deployment", "payments-api", "attention"),
            item("Pod", "payments-api-0", "degraded"),
        ];
        let more = 1..=self.pages.incidents.load(Ordering::SeqCst);
        items.extend(more.map(|index| item("Pod", &format!("payments-api-{index}"), "degraded")));
        let summary = json!({
            "cluster": cluster, "generatedAt": "", "requestedScope": [], "warnings": [], "items": items,
        });
        self.pages.read(
            "Incidents",
            Box::pin(async move { Ok(serde_json::from_value(summary).unwrap()) }),
        )
    }
    fn live_sessions(&self, _mode: kubecove_gpui::backend::SessionRead) -> Read<LiveSessions> {
        if let Some(denied) = self.sessions.denied() {
            return denied;
        }
        let session = |id: &str, context: &str, source: &str| {
            json!({
                "id": id, "clusterContext": context, "kubeconfigSourceKey": source,
                "namespace": "payments", "targetKind": "Pod", "targetName": "payments-api-0",
                "podName": "payments-api-0", "remotePort": 8080, "resolvedPodName": "payments-api-0",
                "resolvedPodPort": 8080, "localPort": 18080, "localAddress": "127.0.0.1",
                "localUrl": "http://127.0.0.1:18080", "status": "listening", "startedAt": "2026-06-29T10:00:00Z",
            })
        };
        // Only scope and popover tests seed listeners. Other tests exercise
        // switching with no active sessions, including in-flight starts.
        let forwards = if self.sessions.seed_forwards {
            vec![
                session("visible", "mock-dev", "kubeconfigSource=active"),
                session("other-source", "mock-dev", "kubeconfigSource=other"),
                session("other-context", "mock-other", "kubeconfigSource=active"),
            ]
        } else {
            Vec::new()
        };
        Box::pin(async move {
            Ok(LiveSessions {
                port_forwards: forwards
                    .into_iter()
                    .map(|forward| serde_json::from_value(forward).unwrap())
                    .collect(),
                exec_sessions: vec![],
                exec_error: None,
                forward_error: None,
                source_key: Some("kubeconfigSource=active".into()),
                show_source_labels: false,
            })
        })
    }
    fn log_stream(&self, target: LogTarget) -> Read<LogStream> {
        self.detail.log_stream(target)
    }
    fn select_log_sources(
        &self,
        _: String,
        _: kubecove_lib::models::LogSourceSelection,
    ) -> Read<bool> {
        Box::pin(async { Ok(false) })
    }
    fn stateful_set_revisions(
        &self,
        _: ResourceSummary,
    ) -> Read<kubecove_lib::models::StatefulSetRevisions> {
        Box::pin(async {
            Err(AppError::new(
                "No StatefulSet fixture",
                AppErrorKind::NotFound,
            ))
        })
    }
    // No native test covers the rollout card, so its read stays open.
    fn rollout_diagnosis(
        &self,
        _: ResourceSummary,
    ) -> Read<kubecove_lib::models::RolloutDiagnosis> {
        Box::pin(std::future::pending())
    }
    fn request_path(&self, _: ResourceSummary) -> Read<kubecove_lib::models::RequestPath> {
        Box::pin(async { Err(AppError::new("No path fixture", AppErrorKind::NotFound)) })
    }
    fn deployment_revisions(&self, _: ResourceSummary) -> Read<Vec<DeploymentRevision>> {
        self.detail.deployment_revisions()
    }
    fn action_state(&self, request: ResourceActionStateRequest) -> Read<ResourceActionState> {
        self.detail.action_state(request)
    }
    fn preview_action(&self, request: ResourceActionRequest) -> Read<ResourceActionPreview> {
        self.detail.preview_action(request)
    }
    fn execute_action(
        &self,
        confirmation: ResourceActionConfirmation,
    ) -> Read<ClusterOperationResult> {
        self.detail.execute_action(confirmation)
    }
    fn resource_yaml(&self, resource: ResourceSummary, mode: YamlViewMode) -> Read<String> {
        self.detail.resource_yaml(resource, mode)
    }
    fn prepare_yaml_apply(&self, request: YamlApplyRequest) -> Read<YamlApplyPreview> {
        self.detail.prepare_yaml_apply(request)
    }
    fn lint_yaml(&self, _: YamlApplyRequest) -> Read<KubernetesYamlLintResult> {
        self.detail.lint_yaml()
    }
    fn apply_yaml(&self, request: YamlApplyRequest) -> Read<YamlApplyResult> {
        self.detail.apply_yaml(request)
    }
    fn namespaces(&self, _: String, _: Option<String>) -> Read<Vec<NamespaceSummary>> {
        self.shell.namespaces()
    }
    fn rbac(&self, _: String) -> Read<RbacInspectionSummary> {
        self.pages.read(
            "RBAC",
            Box::pin(async { Err(AppError::new("RBAC read denied", AppErrorKind::Forbidden)) }),
        )
    }
    fn review_rbac(&self, _: RbacAccessReviewRequest) -> Read<RbacAccessReviewResult> {
        Box::pin(async { Err(AppError::new("Review denied", AppErrorKind::Forbidden)) })
    }
    fn kubeconfig_sources(&self) -> Read<KubeconfigSourcesSummary> {
        self.kubeconfig.sources(self.shell.kubeconfig_sources())
    }
    /// Like the production backend, which cannot persist kubeconfig settings, unless a test
    /// makes source edits writable.
    fn kubeconfig_writes_unavailable(&self) -> Option<&'static str> {
        self.kubeconfig.writes_unavailable()
    }
    fn kubeconfig_source_edits_unavailable(&self) -> Option<&'static str> {
        self.kubeconfig.writes_unavailable()
    }
    fn add_kubeconfig_paths(&self, _: Vec<String>) -> Read<KubeconfigSourcesSummary> {
        self.kubeconfig.add(self.shell.kubeconfig_sources())
    }
    fn pick_kubeconfig_paths(&self) -> Read<Vec<String>> {
        self.kubeconfig.pick()
    }
    fn set_kubeconfig_env_var(&self, _: String) -> Read<KubeconfigSourcesSummary> {
        unreachable!("the settings page must not write when writes are unavailable")
    }
    fn set_show_kubeconfig_source_labels(&self, _: bool) -> Read<KubeconfigSourcesSummary> {
        assert!(self.kubeconfig.writes_unavailable().is_none());
        self.kubeconfig.sources(self.shell.kubeconfig_sources())
    }

    fn helm_releases(&self, _: String) -> Read<HelmReleaseList> {
        let mut releases = self.pages.releases.lock().unwrap().clone();
        releases.extend(self.helm_operations.releases());
        self.pages.read(
            "Helm",
            Box::pin(async move {
                Ok(HelmReleaseList {
                    releases,
                    warnings: vec![],
                })
            }),
        )
    }
    fn helm_release(&self, _: HelmReleaseSummary) -> Read<HelmReleaseDetails> {
        Box::pin(async { Err(AppError::new("No Helm release", AppErrorKind::NotFound)) })
    }
    fn helm_reconciliation(&self, _: HelmReleaseSummary) -> Read<HelmReleaseReconciliation> {
        Box::pin(async { Err(AppError::new("No Helm release", AppErrorKind::NotFound)) })
    }
    fn argo_inspector(&self, _: ArgoApplicationRef) -> Read<ArgoApplicationInspector> {
        Box::pin(async { Err(AppError::new("No Application", AppErrorKind::NotFound)) })
    }
}

const KUBECONFIG_WRITES: &str = "Kubeconfig settings cannot be saved here.";

const MAP_NODE: &str = "mock-dev:apps/v1:Deployment:payments:payments-api";

#[path = "native/adapters.rs"]
mod adapters;
#[path = "native/mcp.rs"]
mod mcp;
