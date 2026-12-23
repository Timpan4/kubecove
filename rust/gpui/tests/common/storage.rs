//! Storage diagnoses exported by `export-storage.ts`.
use super::*;
use kubecove_lib::models::StorageDiagnosis;

impl Fixture {
    pub(super) fn storage_fixture(&self, resource: ResourceSummary) -> Read<StorageDiagnosis> {
        let composed = self
            .diagnosis_case(&resource)
            .and_then(|case| case.storage.as_ref());
        let found = composed
            .into_iter()
            .chain(&self.storage)
            .find(|item| {
                item.cluster == resource.cluster
                    && item.subject.kind == resource.kind
                    && item.subject.namespace == resource.namespace
                    && item.subject.name == resource.name
            })
            .cloned();
        let read = self.timing.read(
            "get_storage_diagnosis",
            &resource.cluster,
            resource.namespace.as_deref().unwrap_or_default(),
            found,
        );
        Box::pin(async move {
            read.await?.ok_or_else(|| {
                AppError::new("No fixture storage diagnosis", AppErrorKind::NotFound)
            })
        })
    }
}
