//! Read-only delivery trace: from a workload or a `GitOps` controller to what runs, who claims it,
//! what was last applied and what holds the next change.
//!
//! `live` observes workloads and Pods, `argo` and `flux` report one controller each, and
//! `verdict` combines them without filling gaps.
pub(super) mod argo;
pub(super) mod consumers;
pub(super) mod flux;
pub(crate) mod flux_operation;
pub(crate) mod list_facts;
pub(super) mod live;
pub(super) mod redact;
mod verdict;

pub use flux::get_flux_automation_trace;

#[cfg(test)]
mod tests;

pub(crate) use consumers::declared;
pub use consumers::get_source_consumers;

use crate::commands::{BackendCancellationRegistry, ClusterAccess, FiniteRead, diagnostic_field};
use crate::models::{
    AppError, AppErrorKind, DeliveryBasis, DeliveryClaim, DeliveryClaimConfirmation,
    DeliveryController, DeliveryDestinationState, DeliveryEvidence, DeliveryGap, DeliveryGapReason,
    DeliveryIdentity, DeliveryObjectRef, DeliveryProvider, DeliveryTargetRole, DeliveryTrace,
    DeliveryTraceTarget,
};
use crate::runtime::State;
use chrono::{SecondsFormat, Utc};
use kube::Client;
use kubecove_kube::commands::helpers::{validate_namespace, validate_path_segment};

/// Workloads read live for one controller. The rest are reported as a truncated read.
pub(super) const MAX_CONTROLLER_WORKLOADS: usize = 8;

/// One controller to read, with the workload whose claim named it.
pub(super) struct ControllerQuery<'a> {
    pub(super) client: &'a Client,
    pub(super) cluster: &'a str,
    pub(super) kind: &'a str,
    pub(super) name: &'a str,
    /// Unknown for a claim that names only an Argo CD Application.
    pub(super) namespace: Option<&'a str>,
    /// The UID the user opened. Another live UID is a gap, never a silent match.
    pub(super) uid: Option<&'a str>,
    /// The object that claims this controller, to confirm against the controller's own report.
    pub(super) managed: Option<&'a DeliveryObjectRef>,
}

struct ControllerRead {
    controller: DeliveryController,
    confirmation: DeliveryClaimConfirmation,
}

pub async fn get_delivery_trace(
    cluster_context: String,
    target: DeliveryTraceTarget,
    kubeconfig_env_var: Option<String>,
    request_id: Option<String>,
    cancel_scope: Option<String>,
    cancellations: State<'_, BackendCancellationRegistry>,
) -> Result<DeliveryTrace, AppError> {
    validate_target(&cluster_context, &target)?;
    FiniteRead::new("get_delivery_trace")
        .label("context", &cluster_context)
        .label("kind", &target.kind)
        .label(
            "namespace",
            target.namespace.as_deref().unwrap_or("<cluster>"),
        )
        .label("name", &target.name)
        .cancellable(&cancellations, cancel_scope, request_id)
        .run(
            Box::pin(async move {
                let client = ClusterAccess::resolve(kubeconfig_env_var.as_deref())?
                    .read_client(&cluster_context)
                    .await?;
                trace(&client, &cluster_context, &target).await
            }),
            |trace| {
                vec![
                    diagnostic_field("controllers", trace.controllers.len()),
                    diagnostic_field("gaps", trace.gaps.len()),
                ]
            },
        )
        .await
}

pub(super) fn validate_target(cluster: &str, target: &DeliveryTraceTarget) -> Result<(), AppError> {
    let supported = match target.role {
        DeliveryTargetRole::Workload => live::is_workload(&target.kind),
        DeliveryTargetRole::Controller => provider_of(&target.kind).is_some(),
    };
    if !supported {
        return Err(AppError::new(
            "unsupported delivery trace kind",
            AppErrorKind::UnsupportedOperation,
        ));
    }
    validate_group(target)?;
    if cluster.trim().is_empty() || target.namespace.is_none() {
        return Err(AppError::new(
            "a delivery trace requires an exact context, namespace and name",
            AppErrorKind::Validation,
        ));
    }
    validate_path_segment(&target.name, "resource name")?;
    validate_namespace(target.namespace.as_deref())
}

/// The kind alone does not name an API: `app.k8s.io` also has an Application. A read of another
/// group's object would be reported as an answer about this one.
fn validate_group(target: &DeliveryTraceTarget) -> Result<(), AppError> {
    let expected = match target.kind.as_str() {
        "Application" => "argoproj.io",
        "Kustomization" => "kustomize.toolkit.fluxcd.io",
        "HelmRelease" => "helm.toolkit.fluxcd.io",
        "Pod" => "",
        _ => "apps",
    };
    let Some(api_version) = target.api_version.as_deref() else {
        return match target.role {
            DeliveryTargetRole::Workload => Ok(()),
            DeliveryTargetRole::Controller => Err(AppError::new(
                "a delivery trace of a controller requires its API version",
                AppErrorKind::Validation,
            )),
        };
    };
    let (group, version) = api_version.split_once('/').unwrap_or(("", api_version));
    if group != expected || version.is_empty() {
        return Err(AppError::new(
            format!(
                "unsupported API version {api_version:?} for a delivery trace of a {}",
                target.kind
            ),
            AppErrorKind::UnsupportedOperation,
        ));
    }
    Ok(())
}

fn provider_of(kind: &str) -> Option<DeliveryProvider> {
    match kind {
        "Application" => Some(DeliveryProvider::Argo),
        "Kustomization" | "HelmRelease" => Some(DeliveryProvider::Flux),
        _ => None,
    }
}

async fn read_controller(
    provider: DeliveryProvider,
    query: &ControllerQuery<'_>,
) -> Result<Result<ControllerRead, DeliveryGap>, AppError> {
    match provider {
        DeliveryProvider::Argo => argo::read(query).await,
        DeliveryProvider::Flux => flux::read(query).await,
    }
}

async fn trace(
    client: &Client,
    cluster: &str,
    target: &DeliveryTraceTarget,
) -> Result<DeliveryTrace, AppError> {
    let mut trace = unread(cluster, target);
    match target.role {
        DeliveryTargetRole::Workload => trace_workload(client, &mut trace).await?,
        DeliveryTargetRole::Controller => trace_controller(client, &mut trace).await?,
    }
    verdict::conclude(&mut trace);
    Ok(trace)
}

/// A trace of `target` before anything is read.
pub(super) fn unread(cluster: &str, target: &DeliveryTraceTarget) -> DeliveryTrace {
    DeliveryTrace {
        cluster: cluster.to_string(),
        read_at: Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
        target: DeliveryObjectRef {
            cluster: cluster.to_string(),
            api_version: target.api_version.clone(),
            kind: target.kind.clone(),
            namespace: target.namespace.clone(),
            name: target.name.clone(),
            uid: target.uid.clone(),
        },
        identity: DeliveryIdentity::Unreadable,
        owner_chain: Vec::new(),
        state: crate::models::DeliveryState::Unverified,
        summary: String::new(),
        claims: Vec::new(),
        claims_conflict: false,
        controllers: Vec::new(),
        workloads: Vec::new(),
        gaps: Vec::new(),
    }
}

async fn trace_workload(client: &Client, trace: &mut DeliveryTrace) -> Result<(), AppError> {
    let Some(owned) = live::resolve(client, trace).await? else {
        return Ok(());
    };
    for claim in owned.claims {
        let managed = &claim.evidence.object;
        let read = read_controller(
            claim.provider,
            &ControllerQuery {
                client,
                cluster: &trace.cluster,
                kind: &claim.kind,
                name: &claim.name,
                namespace: claim.namespace.as_deref(),
                uid: None,
                managed: Some(managed),
            },
        )
        .await?;
        let confirmation = match read {
            Ok(read) => {
                // Two markers, such as a tracking annotation and a label, can name one Application.
                let known = trace.controllers.iter().any(|known| {
                    known.object.uid.is_some() && known.object.uid == read.controller.object.uid
                });
                if known {
                    continue;
                }
                trace.controllers.push(read.controller);
                read.confirmation
            }
            Err(gap) => {
                trace.gaps.push(gap);
                DeliveryClaimConfirmation::Unknown
            }
        };
        trace.claims.push(DeliveryClaim {
            confirmation,
            ..claim
        });
    }
    trace.claims_conflict = trace.claims.len() > 1;
    if let Some(workload) = owned.workload {
        let observed = live::observe(client, &trace.cluster, &workload, &mut trace.gaps).await?;
        trace.workloads.push(observed);
    }
    Ok(())
}

async fn trace_controller(client: &Client, trace: &mut DeliveryTrace) -> Result<(), AppError> {
    let Some(provider) = provider_of(&trace.target.kind) else {
        return Ok(());
    };
    let read = read_controller(
        provider,
        &ControllerQuery {
            client,
            cluster: &trace.cluster,
            kind: &trace.target.kind,
            name: &trace.target.name,
            namespace: trace.target.namespace.as_deref(),
            uid: trace.target.uid.as_deref(),
            managed: None,
        },
    )
    .await?;
    let controller = match read {
        Ok(read) => read.controller,
        Err(gap) => {
            trace.identity = match gap.reason {
                DeliveryGapReason::Missing => DeliveryIdentity::Missing,
                _ => DeliveryIdentity::Unreadable,
            };
            trace.gaps.push(gap);
            return Ok(());
        }
    };
    trace.identity = identity(
        trace.target.uid.as_deref(),
        controller.object.uid.as_deref(),
    );
    if trace.identity == DeliveryIdentity::Replaced {
        trace.gaps.push(replaced_gap(&controller.object));
        return Ok(());
    }
    trace.target.uid.clone_from(&controller.object.uid);
    if controller.destination.state == DeliveryDestinationState::SameCluster {
        let total = controller.managed_workloads.len();
        for reference in controller
            .managed_workloads
            .iter()
            .take(MAX_CONTROLLER_WORKLOADS)
        {
            match live::fetch(client, reference).await? {
                Ok(object) => {
                    let observed =
                        live::observe(client, &trace.cluster, &object, &mut trace.gaps).await?;
                    trace.workloads.push(observed);
                }
                Err(gap) => trace.gaps.push(gap),
            }
        }
        if total > MAX_CONTROLLER_WORKLOADS {
            trace.gaps.push(DeliveryGap {
                reason: DeliveryGapReason::Truncated,
                message: format!(
                    "Read {MAX_CONTROLLER_WORKLOADS} of {total} managed workloads. The rest are unverified."
                ),
                object: Some(controller.object.clone()),
            });
        }
    }
    trace.controllers.push(controller);
    Ok(())
}

pub(super) fn identity(expected: Option<&str>, observed: Option<&str>) -> DeliveryIdentity {
    match (expected, observed) {
        (Some(expected), Some(observed)) if expected == observed => DeliveryIdentity::Verified,
        (Some(_), Some(_)) => DeliveryIdentity::Replaced,
        _ => DeliveryIdentity::NameOnly,
    }
}

pub(super) fn replaced_gap(object: &DeliveryObjectRef) -> DeliveryGap {
    DeliveryGap {
        reason: DeliveryGapReason::Missing,
        message: format!(
            "The {} you opened was replaced. {} now names a different object.",
            object.kind, object.name
        ),
        object: Some(object.clone()),
    }
}

/// The gap a failed read of `object` leaves. Cancellation and an expired sign-in are not evidence
/// gaps, so they stay errors.
pub(super) fn read_gap(
    error: AppError,
    object: DeliveryObjectRef,
) -> Result<DeliveryGap, AppError> {
    let reason = match error.kind {
        AppErrorKind::Cancelled | AppErrorKind::CredentialUnavailable => return Err(error),
        AppErrorKind::Forbidden => DeliveryGapReason::Denied,
        AppErrorKind::NotFound => DeliveryGapReason::Missing,
        _ => DeliveryGapReason::Unavailable,
    };
    let state = match reason {
        DeliveryGapReason::Denied => "you have no permission to read it",
        DeliveryGapReason::Missing => "it does not exist in this context",
        _ => "the read failed",
    };
    Ok(DeliveryGap {
        reason,
        message: format!("{} {}: {state}.", object.kind, object.name),
        object: Some(object),
    })
}

pub(super) fn evidence(
    basis: DeliveryBasis,
    object: &DeliveryObjectRef,
    field: &str,
) -> DeliveryEvidence {
    DeliveryEvidence {
        basis,
        object: object.clone(),
        field: field.to_string(),
        recorded_at: None,
    }
}
