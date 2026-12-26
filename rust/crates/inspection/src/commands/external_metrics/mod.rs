//! Historical metrics and cost from external providers (ADRs 0052 and 0053).
//!
//! Kubernetes decides first whether the user may read the Pods. A provider knows no Kubernetes RBAC,
//! so nothing is requested from it before that, and what it answers is checked against the request.

mod amounts;
mod history;
mod opencost;
mod owners;
mod pods;
mod profiles;
mod promql;
mod store;
#[cfg(test)]
mod tests;
mod transport;

use crate::commands::{BackendCancellationRegistry, ClusterAccess, FiniteRead, diagnostic_field};
use crate::models::{
    AppError, CostAllocation, CostAllocationRequest, ExternalProviderCheck, ExternalProviderKind,
    ExternalProviderList, ExternalProviderListRequest, ExternalProviderProfile,
    ExternalProviderRequest, ExternalProviderSaveRequest, ExternalProviderState, MetricCoverage,
    MetricHistory, MetricHistoryRequest,
};
use crate::runtime::State;
pub use store::ExternalProviderStore;
use transport::{Failure, Provider};

/// Lists the providers of one context. It contacts neither the cluster nor a provider.
pub async fn list_external_providers(
    request: ExternalProviderListRequest,
    providers: State<'_, ExternalProviderStore>,
) -> Result<ExternalProviderList, AppError> {
    let access = ClusterAccess::resolve(request.kubeconfig_env_var.as_deref())?;
    providers.list(&request.cluster_context, access.source_key())
}

pub async fn save_external_provider(
    request: ExternalProviderSaveRequest,
    providers: State<'_, ExternalProviderStore>,
) -> Result<ExternalProviderProfile, AppError> {
    let access = ClusterAccess::resolve(request.kubeconfig_env_var.as_deref())?;
    providers.save(request, access.source_key())
}

/// Removes the profile and its stored credential.
pub async fn remove_external_provider(
    request: ExternalProviderRequest,
    providers: State<'_, ExternalProviderStore>,
) -> Result<(), AppError> {
    let access = ClusterAccess::resolve(request.kubeconfig_env_var.as_deref())?;
    providers.remove(
        &request.provider_id,
        &request.cluster_context,
        access.source_key(),
    )
}

pub async fn check_external_provider(
    request: ExternalProviderRequest,
    request_id: Option<String>,
    cancel_scope: Option<String>,
    providers: State<'_, ExternalProviderStore>,
    cancellations: State<'_, BackendCancellationRegistry>,
) -> Result<ExternalProviderCheck, AppError> {
    FiniteRead::new("check_external_provider")
        .label("context", &request.cluster_context)
        .cancellable(&cancellations, cancel_scope, request_id)
        .run(
            async {
                let access = ClusterAccess::resolve(request.kubeconfig_env_var.as_deref())?;
                let provider = Provider::open(
                    &providers,
                    &request.provider_id,
                    &access,
                    &request.cluster_context,
                )
                .await?;
                let checked = match provider.kind() {
                    ExternalProviderKind::Prometheus => history::check(&provider).await,
                    ExternalProviderKind::OpenCost => opencost::check(&provider, now()).await,
                };
                match checked {
                    Ok(version) => Ok(ExternalProviderCheck {
                        state: ExternalProviderState::Reachable,
                        version,
                        message: "The provider answered as expected.".into(),
                    }),
                    Err(Failure::Cancelled) => Err(AppError::cancelled()),
                    Err(failure) => Ok(ExternalProviderCheck {
                        state: failure.state(),
                        version: None,
                        message: failure.message(provider.kind()),
                    }),
                }
            },
            |check| vec![diagnostic_field("state", format!("{:?}", check.state))],
        )
        .await
}

pub async fn get_metric_history(
    request: MetricHistoryRequest,
    request_id: Option<String>,
    cancel_scope: Option<String>,
    providers: State<'_, ExternalProviderStore>,
    cancellations: State<'_, BackendCancellationRegistry>,
) -> Result<MetricHistory, AppError> {
    FiniteRead::new("get_metric_history")
        .label("context", &request.cluster_context)
        .label("kind", &request.target.kind)
        .cancellable(&cancellations, cancel_scope, request_id)
        .run(
            async {
                let access = ClusterAccess::resolve(request.kubeconfig_env_var.as_deref())?;
                history::read(&providers, &access, &request, now()).await
            },
            |history| {
                let series: usize = history.results.iter().map(|row| row.series.len()).sum();
                vec![
                    diagnostic_field("pods", history.pods.len()),
                    diagnostic_field("series", series),
                    diagnostic_field(
                        "incomplete",
                        history
                            .results
                            .iter()
                            .filter(|row| row.coverage != MetricCoverage::Complete)
                            .count(),
                    ),
                ]
            },
        )
        .await
}

pub async fn get_cost_allocation(
    request: CostAllocationRequest,
    request_id: Option<String>,
    cancel_scope: Option<String>,
    providers: State<'_, ExternalProviderStore>,
    cancellations: State<'_, BackendCancellationRegistry>,
) -> Result<CostAllocation, AppError> {
    FiniteRead::new("get_cost_allocation")
        .label("context", &request.cluster_context)
        .cancellable(&cancellations, cancel_scope, request_id)
        .run(
            async {
                let access = ClusterAccess::resolve(request.kubeconfig_env_var.as_deref())?;
                opencost::read(&providers, &access, &request, now()).await
            },
            |cost| {
                vec![
                    diagnostic_field("rows", cost.rows.len()),
                    diagnostic_field("gaps", cost.gaps.len()),
                ]
            },
        )
        .await
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}
