//! What a review shows besides the write: ownership, sources, what waits and what can go wrong.
//! Evidence that cannot be read becomes a gap and never stops the review.
use super::target::{Live, reference};
use super::{plan, release};
use crate::commands::BackendCancellationRegistry;
use crate::commands::delivery::flux_operation::{self, SourceArtifact};
use crate::commands::delivery::get_source_consumers;
use crate::models::{
    AppError, AppErrorKind, DeliveryBasis, DeliveryBlocker, DeliveryBlockerKind, DeliveryClaim,
    DeliveryGap, DeliveryGapReason, DeliveryIdentity, DeliveryObjectRef, DeliveryProvider,
    DeliveryRevision, DeliveryRevisionRole, DeliverySource, FluxOperationConsumers,
    FluxOperationKind, FluxOperationRequest, FluxQueuedChange, FluxQueuedState, SourceConsumers,
    SourceConsumersScope, SourceConsumersTarget,
};
use crate::runtime::State;
use kube::Client;
use kubecove_kube::commands::ClusterLiveStore;
use serde_json::Value;
use std::time::Duration;

/// For each group of reads that only adds context.
const CONTEXT_TIMEOUT: Duration = Duration::from_secs(8);
const MAX_CONSUMERS: usize = 20;

#[derive(Default)]
pub(super) struct Details {
    pub(super) sources: Vec<DeliverySource>,
    pub(super) revisions: Vec<DeliveryRevision>,
    pub(super) blockers: Vec<DeliveryBlocker>,
    pub(super) consumers: Option<FluxOperationConsumers>,
    pub(super) gaps: Vec<DeliveryGap>,
}

pub(super) async fn read(
    client: &Client,
    live: &Live,
    request: &FluxOperationRequest,
    live_store: State<'_, ClusterLiveStore>,
    cancellations: State<'_, BackendCancellationRegistry>,
) -> Result<Details, AppError> {
    if live.applies() {
        controller(client, live, request).await
    } else {
        source(request, live_store, cancellations).await
    }
}

/// The artifact this review is about. It is read before what the review shows, so a newer one that
/// arrives in between makes the confirmation stale. A source that cannot be read is a gap there.
pub(super) async fn artifact(
    client: &Client,
    live: &Live,
    request: &FluxOperationRequest,
) -> Option<SourceArtifact> {
    if !live.applies() || request.operation == FluxOperationKind::Suspend {
        return None;
    }
    let object = reference(&request.target);
    let read = flux_operation::artifact(client, &object, &live.object);
    let read = tokio::time::timeout(CONTEXT_TIMEOUT, read).await;
    read.ok()?.ok()?
}

async fn controller(
    client: &Client,
    live: &Live,
    request: &FluxOperationRequest,
) -> Result<Details, AppError> {
    let object = reference(&request.target);
    let read = tokio::time::timeout(CONTEXT_TIMEOUT, flux_operation::controller(client, &object));
    let controller = match read.await {
        Ok(Ok(Ok(controller))) => controller,
        Ok(Ok(Err(gap))) => return Ok(only(gap)),
        Ok(Err(error)) if ends_review(&error) => return Err(error),
        Ok(Err(_)) => {
            return Ok(only(unread(
                "The sources and dependencies could not be read.",
                object,
            )));
        }
        Err(_) => {
            return Ok(only(unread(
                "The sources and dependencies were not read in time.",
                object,
            )));
        }
    };
    let target_reference = &controller.object;
    Ok(Details {
        blockers: controller
            .blockers
            .into_iter()
            .filter(|blocker| {
                !(live.suspended()
                    && blocker.kind == DeliveryBlockerKind::Suspended
                    && blocker.inspect == *target_reference)
            })
            .collect(),
        sources: controller.sources,
        revisions: controller.revisions,
        consumers: None,
        gaps: controller.gaps,
    })
}

async fn source(
    request: &FluxOperationRequest,
    live_store: State<'_, ClusterLiveStore>,
    cancellations: State<'_, BackendCancellationRegistry>,
) -> Result<Details, AppError> {
    let target = &request.target;
    let read = tokio::time::timeout(
        CONTEXT_TIMEOUT,
        get_source_consumers(
            target.cluster_context.clone(),
            SourceConsumersTarget {
                kind: target.kind.clone(),
                namespace: target.namespace.clone(),
                name: target.name.clone(),
                uid: Some(target.uid.clone()),
            },
            SourceConsumersScope::default(),
            request.kubeconfig_env_var.clone(),
            None,
            None,
            live_store,
            cancellations,
        ),
    );
    match read.await {
        Ok(Ok(found)) => Ok(consumers(found)),
        Ok(Err(error)) if ends_review(&error) => Err(error),
        Ok(Err(_)) => Ok(only(unread(
            "The objects that use this source could not be read.",
            reference(target),
        ))),
        Err(_) => Ok(only(unread(
            "The objects that use this source were not read in time.",
            reference(target),
        ))),
    }
}

/// Keeps what Flux itself follows. A match by repository address does not react to this source.
fn consumers(found: SourceConsumers) -> Details {
    let all_listed = found.total <= found.consumers.len();
    let objects: Vec<_> = found
        .consumers
        .into_iter()
        .filter(|consumer| {
            consumer.provider == DeliveryProvider::Flux && consumer.basis != DeliveryBasis::Inferred
        })
        .map(|consumer| consumer.object)
        .collect();
    let gaps = found
        .gaps
        .into_iter()
        .chain(found.coverage.into_iter().flat_map(|context| context.gaps))
        .collect();
    Details {
        consumers: (found.identity == DeliveryIdentity::Verified).then(|| FluxOperationConsumers {
            total: objects.len(),
            complete: found.complete && all_listed,
            objects: objects.into_iter().take(MAX_CONSUMERS).collect(),
        }),
        gaps,
        ..Details::default()
    }
}

fn only(gap: DeliveryGap) -> Details {
    Details {
        gaps: vec![gap],
        ..Details::default()
    }
}

fn unread(message: &str, object: DeliveryObjectRef) -> DeliveryGap {
    DeliveryGap {
        reason: DeliveryGapReason::Unavailable,
        message: message.into(),
        object: Some(object),
    }
}

/// Cancellation and an expired sign-in are not gaps in the evidence.
fn ends_review(error: &AppError) -> bool {
    matches!(
        error.kind,
        AppErrorKind::Cancelled | AppErrorKind::CredentialUnavailable
    )
}

/// The declared `spec.dependsOn`. Only a Kustomization or `HelmRelease` has one, of its own kind.
pub(super) fn dependencies(live: &Live, request: &FluxOperationRequest) -> Vec<DeliveryObjectRef> {
    if !live.applies() {
        return Vec::new();
    }
    let target = &request.target;
    live.at("/spec/dependsOn")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|dependency| {
            let text = |key: &str| {
                dependency
                    .get(key)?
                    .as_str()
                    .filter(|text| !text.is_empty())
            };
            Some(DeliveryObjectRef {
                name: text("name")?.to_string(),
                namespace: Some(text("namespace").unwrap_or(&target.namespace).to_string()),
                uid: None,
                ..reference(target)
            })
        })
        .collect()
}

/// The revision the first source offers, and the one that is applied. An applied revision without a
/// position may be of an earlier source or attempt.
fn delivered(details: &Details) -> (Option<&DeliveryRevision>, Option<&DeliveryRevision>) {
    let first = |role: DeliveryRevisionRole, placed: bool| {
        details.revisions.iter().find(|revision| {
            revision.role == role
                && match revision.source_index {
                    Some(index) => index == 0,
                    None => !placed,
                }
        })
    };
    (
        first(DeliveryRevisionRole::Available, true),
        first(DeliveryRevisionRole::Applied, false),
    )
}

pub(super) fn intended_revisions(operation: FluxOperationKind, details: &Details) -> Vec<String> {
    if operation == FluxOperationKind::Suspend {
        return Vec::new();
    }
    delivered(details)
        .0
        .map(|revision| revision.value.clone())
        .into_iter()
        .collect()
}

pub(super) fn queued_change(live: &Live, details: &Details) -> Option<FluxQueuedChange> {
    if !live.suspended() {
        return None;
    }
    let (available, applied) = delivered(details);
    let (state, message) = match (available, applied) {
        _ if !live.applies() => (
            FluxQueuedState::Unknown,
            "Flux does not check a suspended source, so it is unknown whether a newer revision exists."
                .to_string(),
        ),
        (Some(available), Some(applied))
            if available.value == applied.value && applied.source_index.is_none() =>
        (
            FluxQueuedState::Unknown,
            format!(
                "The source offers {}, which is also the last applied revision. That one may come from an earlier source or attempt, so it is unknown whether a change waits.",
                available.value
            ),
        ),
        (Some(available), Some(applied)) if available.value == applied.value => (
            FluxQueuedState::None,
            "The source offers the revision that is already applied. Changes to the object itself take effect when it resumes."
                .to_string(),
        ),
        (Some(available), Some(applied)) => (
            FluxQueuedState::Waiting,
            format!(
                "Revision {} waits. The last applied revision is {}{}.",
                available.value,
                applied.value,
                if applied.source_index.is_none() {
                    ", which may come from an earlier source or attempt"
                } else {
                    ""
                }
            ),
        ),
        (Some(available), None) => (
            FluxQueuedState::Waiting,
            format!(
                "Revision {} waits. No applied revision is reported.",
                available.value
            ),
        ),
        (None, _) => (
            FluxQueuedState::Unknown,
            "The revisions that Flux reports do not show whether a change waits.".to_string(),
        ),
    };
    Some(FluxQueuedChange {
        state,
        message,
        available: available.cloned(),
        applied: applied.cloned(),
    })
}

/// Facts to read before confirming, most important first.
pub(super) fn warnings(
    operation: FluxOperationKind,
    live: &Live,
    owners: &[DeliveryClaim],
    side_effects: &[String],
) -> Vec<String> {
    let title = &live.title;
    let mut warnings = Vec::new();
    let suspends = operation == FluxOperationKind::Suspend;
    if suspends || operation == FluxOperationKind::Resume {
        for owner in owners {
            let itself = owner.provider == DeliveryProvider::Flux
                && owner.kind == live.kind
                && Some(&owner.name) == live.object.metadata.name.as_ref()
                && owner.namespace == live.object.metadata.namespace;
            if itself && suspends {
                warnings.push(format!(
                    "{title} manages itself. While it is suspended, a change in Git cannot resume it."
                ));
            } else {
                warnings.push(format!(
                    "{} manages this object. If its source sets spec.suspend, it writes that value back. Change it there to keep it.",
                    owner_name(owner)
                ));
            }
        }
    }
    if operation == FluxOperationKind::Resume
        && live.kind == "HelmRelease"
        && release::failures(live) > 0
    {
        warnings
            .push("Resuming also clears the failure counts, so Flux retries the release.".into());
    }
    if suspends && live.applies() {
        warnings.push(format!(
            "If {title} is deleted while it is suspended, Flux leaves what it applied in the cluster."
        ));
    }
    if !suspends
        && live
            .annotation(plan::REQUESTED_AT)
            .filter(|token| !token.is_empty())
            .is_some_and(|token| live.text("/status/lastHandledReconcileAt") != Some(token))
    {
        warnings
            .push("Flux has not handled an earlier request yet. This one replaces it.".to_string());
    }
    if !side_effects.is_empty() {
        warnings.push(format!(
            "The cluster also changes {} when this is written.",
            side_effects.join(", ")
        ));
    }
    warnings
}

fn owner_name(owner: &DeliveryClaim) -> String {
    let provider = match owner.provider {
        DeliveryProvider::Argo => "Argo CD",
        DeliveryProvider::Flux => "Flux",
    };
    match &owner.namespace {
        Some(namespace) => format!("{provider} {} {namespace}/{}", owner.kind, owner.name),
        None => format!("{provider} {} {}", owner.kind, owner.name),
    }
}
