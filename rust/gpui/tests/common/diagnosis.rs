//! Objects of the `workload-diagnosis` shell read phase and every Details read about them,
//! exported from `src/lib/tauri-dev-mock-composition.ts`.
use super::Fixture;
use kubecove_gpui::backend::Read;
use kubecove_lib::models::{
    AppError, AppErrorKind, DeliveryTrace, RequestPath, ResourceDetailsFull, ResourceEventSummary,
    ResourceSummary, RolloutDiagnosis, StorageDiagnosis, WorkloadDiagnosis,
};
use serde::Deserialize;

#[derive(Deserialize)]
pub struct Case {
    details: ResourceDetailsFull,
    diagnosis: Option<WorkloadDiagnosis>,
    pub(super) events: Option<Vec<ResourceEventSummary>>,
    pub(super) rollout: Option<RolloutDiagnosis>,
    pub(super) storage: Option<StorageDiagnosis>,
    pub(super) delivery: Option<DeliveryTrace>,
    pub(super) path: Option<RequestPath>,
}

impl Fixture {
    fn diagnosis_cases(&self) -> &[Case] {
        if *self.shell_read_phase.lock().unwrap() == "workload-diagnosis" {
            &self.detail_tabs.diagnoses
        } else {
            &[]
        }
    }

    pub(super) fn diagnosis_case(&self, resource: &ResourceSummary) -> Option<&Case> {
        let namespace = resource.namespace.as_deref();
        self.named_case(&resource.cluster, &resource.kind, namespace, &resource.name)
    }

    pub(super) fn named_case(
        &self,
        cluster: &str,
        kind: &str,
        namespace: Option<&str>,
        name: &str,
    ) -> Option<&Case> {
        self.diagnosis_cases().iter().find(|case| {
            let summary = &case.details.summary;
            summary.cluster == cluster
                && summary.kind == kind
                && summary.namespace.as_deref() == namespace
                && summary.name == name
        })
    }

    pub(super) fn diagnosis_all_details(&self) -> impl Iterator<Item = &ResourceDetailsFull> {
        self.diagnosis_cases().iter().map(|case| &case.details)
    }

    pub(super) fn diagnosis_fixture(&self, resource: ResourceSummary) -> Read<WorkloadDiagnosis> {
        let found = if *self.shell_read_phase.lock().unwrap() == "workload-diagnosis" {
            self.diagnosis_case(&resource)
                .filter(|case| case.details.summary.uid == resource.uid)
                .and_then(|case| case.diagnosis.clone())
        } else {
            // Other mock objects report no replica counts, so they are read and have nothing to explain.
            Some(nothing(&resource))
        };
        let read = self.timing.read(
            "get_workload_diagnosis",
            &resource.cluster,
            resource.namespace.as_deref().unwrap_or_default(),
            found,
        );
        Box::pin(async move {
            read.await?
                .ok_or_else(|| AppError::new("No fixture diagnosis", AppErrorKind::NotFound))
        })
    }
}

fn nothing(resource: &ResourceSummary) -> WorkloadDiagnosis {
    let object = serde_json::json!({"cluster": resource.cluster, "kind": resource.kind, "name": resource.name});
    serde_json::from_value(serde_json::json!({
        "cluster": resource.cluster, "readAt": "2026-06-29T09:25:00Z", "object": object, "owners": [], "gaps": []
    }))
    .unwrap()
}
