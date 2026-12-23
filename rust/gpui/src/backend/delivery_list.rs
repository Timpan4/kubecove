//! One context's finite reads for the delivery list: two detections, the Applications, and the
//! Flux kinds that deliver something. The commands are the ones the GitOps page uses.

use crate::deliveries::{ContextDeliveries, FLUX_LISTS, FluxList, Lists};
use chrono::Utc;
use kubecove_lib::{
    commands,
    models::{
        AppError, ArgoApplicationSummary, FluxDetectionSummary, FluxResourceKind,
        FluxResourceSummary, VersionedList,
    },
};
use std::future::Future;

/// Where the reads go: the local cluster access, or a KubeCove server.
pub(super) trait Source: Sync {
    fn detect_argo(&self) -> impl Future<Output = Result<bool, AppError>> + Send;
    fn applications(
        &self,
    ) -> impl Future<Output = Result<VersionedList<ArgoApplicationSummary>, AppError>> + Send;
    fn detect_flux(&self) -> impl Future<Output = Result<FluxDetectionSummary, AppError>> + Send;
    fn flux(
        &self,
        kind: FluxResourceKind,
    ) -> impl Future<Output = Result<VersionedList<FluxResourceSummary>, AppError>> + Send;
}

/// Each failed read stays its own gap beside the lists that were read.
pub(super) async fn read(
    context: String,
    source: impl Source,
) -> Result<ContextDeliveries, AppError> {
    let applications = async {
        Ok(if source.detect_argo().await? {
            Some(source.applications().await.map(|list| list.items))
        } else {
            None
        })
    };
    let flux = async {
        let detection = source.detect_flux().await?;
        if !detection.detected {
            return Ok(None);
        }
        let reads = detection.kinds.into_iter().filter_map(|kind| {
            let (_, label) = FLUX_LISTS.iter().find(|(name, _)| *name == kind.kind)?;
            let list = source.flux(kind);
            Some(async move { (*label, list.await.map(|list| list.items)) })
        });
        let lists: Vec<FluxList> = futures_util::future::join_all(reads).await;
        Ok(Some(lists))
    };
    let (applications, flux) = futures_util::join!(applications, flux);
    let lists = Lists { applications, flux };
    Ok(ContextDeliveries::new(&context, lists, Utc::now()))
}

pub(super) struct Native(pub String);

impl Source for Native {
    async fn detect_argo(&self) -> Result<bool, AppError> {
        commands::detect_argocd(self.0.clone(), None).await
    }
    async fn applications(&self) -> Result<VersionedList<ArgoApplicationSummary>, AppError> {
        commands::list_argocd_applications(self.0.clone(), None).await
    }
    async fn detect_flux(&self) -> Result<FluxDetectionSummary, AppError> {
        commands::detect_flux(self.0.clone(), None).await
    }
    async fn flux(
        &self,
        kind: FluxResourceKind,
    ) -> Result<VersionedList<FluxResourceSummary>, AppError> {
        commands::list_flux_resources(self.0.clone(), kind, None).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kubecove_lib::models::AppErrorKind;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    /// Argo CD whose Application list is denied beside a readable Flux with four kinds.
    struct Denied(Arc<AtomicUsize>);

    impl Source for Denied {
        async fn detect_argo(&self) -> Result<bool, AppError> {
            self.0.fetch_add(1, Ordering::Relaxed);
            Ok(true)
        }
        async fn applications(&self) -> Result<VersionedList<ArgoApplicationSummary>, AppError> {
            self.0.fetch_add(1, Ordering::Relaxed);
            Err(AppError::new("denied", AppErrorKind::Forbidden))
        }
        async fn detect_flux(&self) -> Result<FluxDetectionSummary, AppError> {
            self.0.fetch_add(1, Ordering::Relaxed);
            let kind = |kind: &str| {
                serde_json::json!({
                    "group": "g", "version": "v1", "apiVersion": "g/v1", "kind": kind,
                    "plural": "p", "namespaced": true, "category": "c",
                })
            };
            let kinds = ["Kustomization", "HelmRelease", "GitRepository", "Alert"].map(kind);
            Ok(serde_json::from_value(serde_json::json!({
                "detected": true, "missingKinds": [], "kinds": kinds,
            }))
            .expect("detection"))
        }
        async fn flux(
            &self,
            _: FluxResourceKind,
        ) -> Result<VersionedList<FluxResourceSummary>, AppError> {
            self.0.fetch_add(1, Ordering::Relaxed);
            Ok(serde_json::from_value(serde_json::json!({ "items": [] })).expect("list"))
        }
    }

    #[test]
    fn reads_five_lists_per_context_and_keeps_a_denied_one_as_a_gap() {
        let reads = Arc::new(AtomicUsize::new(0));
        let deliveries =
            futures_util::FutureExt::now_or_never(read("prod".into(), Denied(reads.clone())))
                .expect("no read waits")
                .expect("deliveries");
        assert_eq!(reads.load(Ordering::Relaxed), 5);
        let labels: Vec<_> = deliveries
            .reads
            .iter()
            .map(|read| (read.label, read.error.is_some()))
            .collect();
        assert_eq!(
            labels,
            [
                ("Applications", true),
                ("Kustomizations", false),
                ("HelmReleases", false)
            ]
        );
    }
}
