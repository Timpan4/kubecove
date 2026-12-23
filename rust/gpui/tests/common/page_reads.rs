use super::*;
use kubecove_gpui::backend::{discovered_key, watch_signature};
use kubecove_lib::models::{StreamMessage, VersionedList, WatchResourceTarget};
use serde::de::DeserializeOwned;

impl Fixture {
    pub(super) fn event_target_fixture(
        &self,
        context: String,
        kind: String,
        name: String,
        namespace: Option<String>,
    ) -> Read<ResourceDetailsFull> {
        let detail = self
            .details
            .iter()
            .chain(self.diagnosis_all_details())
            .find(|detail| {
                let row = &detail.summary;
                row.cluster == context
                    && row.kind == kind
                    && row.name == name
                    && row.namespace == namespace
            })
            .cloned();
        let read = self
            .timing
            .read("get_resource_details", &context, "", detail);
        Box::pin(async move {
            read.await?
                .ok_or_else(|| AppError::new("Involved object missing", AppErrorKind::NotFound))
        })
    }

    pub(super) fn workspace_events_fixture(
        &self,
        context: String,
        namespace: Option<String>,
    ) -> Read<kubecove_lib::models::WorkspaceEvents> {
        let mut events = self.workspace_events.clone();
        events.items.retain(|item| {
            item.cluster == context && (namespace.is_none() || item.namespace == namespace)
        });
        let command = "list_workspace_events";
        self.coverage_read(
            command,
            self.timing.read(
                command,
                &context,
                namespace.as_deref().unwrap_or_default(),
                events,
            ),
        )
    }

    // Shared fixture module; only the parity test crate drives replay.
    #[allow(dead_code)]
    pub fn replay_page_reads(&self, phase: &str) {
        *self.page_read_phase.lock().unwrap() = phase.into();
        self.live.page_change();
    }

    pub(super) fn page_read<T: DeserializeOwned + Send + 'static>(
        &self,
        command: &str,
        base: Read<T>,
    ) -> Read<T> {
        let phase = self.page_read_phase.lock().unwrap().clone();
        let updated = self.page_reads.get(command).cloned();
        Box::pin(async move {
            if phase == "failed" {
                return Err(AppError::new(
                    "Scripted page refresh failure",
                    AppErrorKind::Network,
                ));
            }
            if phase == "updated"
                && let Some(value) = updated
            {
                return Ok(serde_json::from_value(value).expect("exported page response"));
            }
            base.await
        })
    }

    /// The GitOps inventory read, shaped by the scripted Argo inventory mode.
    pub(super) fn gitops_fixture(&self, context: String) -> Read<GitOpsInventory> {
        let mode = self.argo.inventory_mode.lock().unwrap().clone();
        let no_images = *self.gitops_controller_mode.lock().unwrap() == "noFluxImages";
        let read = self
            .timing
            .wrap("detect_argocd", &context, self.page_gitops(&mode));
        Box::pin(async move {
            if mode == "unavailable" {
                return Err(AppError::new(
                    "Fixture provider detection unavailable",
                    AppErrorKind::Cluster,
                ));
            }
            let mut result = read.await?;
            if no_images && let Some(flux) = &mut result.flux {
                flux.retain(|row| row.resource_kind.group != "image.toolkit.fluxcd.io");
            }
            match mode.as_str() {
                "absent" => {
                    result.argo = None;
                    result.flux = None;
                    result.app_sets.clear();
                    result.projects.clear();
                }
                "empty" => result.argo = Some(vec![]),
                "partial" => {
                    result.argo = Some(vec![]);
                    result.list_error = Some(AppError::new(
                        "Fixture Argo inventory unavailable",
                        AppErrorKind::Cluster,
                    ));
                }
                _ => {}
            }
            Ok(result)
        })
    }

    /// The controller health of the scripted mode.
    pub(super) fn gitops_controllers_fixture(
        &self,
        context: &str,
    ) -> Read<kubecove_lib::models::GitOpsControllerHealth> {
        let mode = self.gitops_controller_mode.lock().unwrap().clone();
        let mode = if mode.is_empty() { "healthy" } else { &mode };
        let health = self.gitops_controllers[mode].clone();
        self.timing
            .read("get_gitops_controller_health", context, "", health)
    }

    fn page_gitops(&self, mode: &str) -> Read<GitOpsInventory> {
        let phase = self.page_read_phase.lock().unwrap().clone();
        let appsets = self.page_reads.get("list_argocd_appsets").cloned();
        let flux = self.page_reads.get("list_flux_resources").cloned();
        let read = self.gitops.inventory(mode);
        // Every listed kind reports the mock list version, as tauri-dev-mock-argo.ts does.
        let version = self.list_version();
        let flux_keys: Vec<_> = self
            .kinds
            .iter()
            .filter(|kind| kind.group.ends_with("toolkit.fluxcd.io"))
            .map(|kind| discovered_key(kind, None))
            .collect();
        Box::pin(async move {
            if phase == "failed" {
                return Err(AppError::new(
                    "Scripted page refresh failure",
                    AppErrorKind::Network,
                ));
            }
            let mut data = read.await?;
            let argo_keys = kubecove_gpui::gitops::ARGO_KINDS
                .map(|(kind, plural)| kubecove_gpui::gitops::argo_watch_key(kind, plural));
            let mut listed = Vec::new();
            if data.argo.is_some() {
                listed.extend(&argo_keys);
            }
            if data.flux.is_some() {
                listed.extend(&flux_keys);
            }
            for key in listed {
                data.versions.insert(watch_signature(key), version.clone());
            }
            if phase == "updated"
                && let Some(value) = appsets
            {
                let list: VersionedList<_> =
                    serde_json::from_value(value).expect("exported ApplicationSets");
                data.app_sets = list.items;
            }
            if phase == "updated"
                && let Some(value) = flux
            {
                let list: VersionedList<_> =
                    serde_json::from_value(value).expect("exported Flux resources");
                data.flux = Some(list.items);
            }
            Ok(data)
        })
    }
}

impl super::live_data::LiveData {
    // Shared fixture module; only the parity test crate drives replay.
    #[allow(dead_code)]
    pub(super) fn page_change(&self) {
        let mut state = self.state.lock().unwrap();
        state.watches.retain(|watch| !watch.sender.is_closed());
        for watch in &state.watches {
            let target = &watch.target;
            let sender = &watch.sender;
            if let kubecove_gpui::backend::WatchTarget::Resource { key, .. } = target
                && matches!(
                    key.resource_kind.kind.as_str(),
                    "ApplicationSet" | "Kustomization"
                )
            {
                let _ = sender.send(StreamMessage::ResourceChanged {
                    stream_id: "fixture".into(),
                    target: WatchResourceTarget {
                        cluster: "mock-dev".into(),
                        kind: key.resource_kind.kind.clone(),
                        namespace: None,
                        name: None,
                    },
                    action: "applied".into(),
                });
            }
        }
    }
}
