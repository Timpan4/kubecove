//! The delivery list's reads of a context on the selected server.
use super::*;
use crate::backend::delivery_list::Source;

pub(super) struct Server(pub Arc<RemoteConnectionStore>, pub String);

impl Server {
    async fn get<T: DeserializeOwned>(&self, command: &str) -> Result<T, AppError> {
        let args = json!({"clusterContext": self.1});
        invoke(self.0.clone(), command, args).await
    }
}

impl Source for Server {
    async fn detect_argo(&self) -> Result<bool, AppError> {
        self.get("detect_argocd").await
    }
    async fn applications(&self) -> Result<VersionedList<ArgoApplicationSummary>, AppError> {
        self.get("list_argocd_applications").await
    }
    async fn detect_flux(&self) -> Result<FluxDetectionSummary, AppError> {
        self.get("detect_flux").await
    }
    async fn flux(
        &self,
        kind: FluxResourceKind,
    ) -> Result<VersionedList<FluxResourceSummary>, AppError> {
        let args = json!({"clusterContext": self.1, "resourceKind": kind});
        invoke(self.0.clone(), "list_flux_resources", args).await
    }
}
