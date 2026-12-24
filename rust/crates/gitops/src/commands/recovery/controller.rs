//! The exact controller object an operation was sent to, read once for the snapshot or a report.
use super::stages::Operation;
use super::workloads::{Observed, same_object};
use super::{argo, flux};
use crate::commands::delivery::argo::report::{Report, items, text};
use crate::commands::delivery::argo::{GROUP, find_application};
use crate::commands::delivery::flux::object::{FluxObject, Reader, title};
use crate::commands::delivery::flux::{Inventory, destination};
use crate::commands::delivery::live::is_workload;
use crate::commands::delivery::{ControllerQuery, identity, read_gap, replaced_gap};
use crate::commands::gitops_crd::discover_api_resources;
use crate::commands::json::at;
use crate::models::{
    AppError, DeliveryDestinationState, DeliveryGap, DeliveryGapReason, DeliveryIdentity,
    DeliveryObjectRef, DeliveryProvider, DeliveryRevisionRole, RecoveryOperationMark,
    RecoveryRequest, RecoverySnapshot, RecoveryTarget,
};
use kube::Client;
use kube::api::DynamicObject;
use kube::core::ObjectMeta;
use serde_json::Value;

pub(super) enum Controller {
    Argo {
        object: DeliveryObjectRef,
        app: DynamicObject,
    },
    Flux(FluxObject<'static>),
}

/// The workloads a controller reports it manages in this cluster.
#[derive(Default)]
pub(super) struct Managed {
    pub(super) workloads: Vec<DeliveryObjectRef>,
    /// Whether the list is known to have every one.
    pub(super) complete: bool,
    /// It applies to another cluster, so objects with these names here are not its workloads.
    pub(super) remote: bool,
    pub(super) gaps: Vec<DeliveryGap>,
}

/// Reads the target. Another UID under its name is a gap: that object is never followed.
pub(super) async fn read(
    client: &Client,
    cluster: &str,
    target: &RecoveryTarget,
) -> Result<Result<Controller, DeliveryGap>, AppError> {
    let read = if target.kind == "Application" {
        read_application(client, cluster, target).await?
    } else {
        read_flux(client, cluster, target).await?
    };
    let controller = match read {
        Ok(controller) => controller,
        Err(gap) => return Ok(Err(gap)),
    };
    let object = controller.object();
    if identity(Some(&target.uid), object.uid.as_deref()) == DeliveryIdentity::Verified {
        Ok(Ok(controller))
    } else {
        Ok(Err(replaced_gap(object)))
    }
}

async fn read_application(
    client: &Client,
    cluster: &str,
    target: &RecoveryTarget,
) -> Result<Result<Controller, DeliveryGap>, AppError> {
    let requested = DeliveryObjectRef {
        uid: None,
        ..reference(cluster, target)
    };
    let resources = match discover_api_resources(client, &[GROUP]).await {
        Ok(resources) => resources,
        Err(error) => return Ok(Err(read_gap(error, requested)?)),
    };
    let query = ControllerQuery {
        client,
        cluster,
        kind: &target.kind,
        name: &target.name,
        namespace: Some(&target.namespace),
        uid: Some(&target.uid),
        managed: None,
    };
    Ok(
        match find_application(&query, &resources, requested).await? {
            Ok(app) => {
                let object = Report::new(cluster, &app).object;
                Ok(Controller::Argo { object, app })
            }
            Err(gap) => Err(gap),
        },
    )
}

async fn read_flux(
    client: &Client,
    cluster: &str,
    target: &RecoveryTarget,
) -> Result<Result<Controller, DeliveryGap>, AppError> {
    let reader = match Reader::discover(client, cluster, &target.kind).await {
        Ok(reader) => reader,
        Err(error) => {
            let requested = DeliveryObjectRef {
                uid: None,
                ..reference(cluster, target)
            };
            return Ok(Err(read_gap(error, requested)?));
        }
    };
    let reference = reader.reference(&target.kind, &target.namespace, &target.name);
    Ok(match reader.get(&reference).await? {
        Ok(object) => Ok(Controller::Flux(object)),
        Err(gap) => Err(gap),
    })
}

/// The object the request names, whether or not it was read.
pub(super) fn reference(cluster: &str, target: &RecoveryTarget) -> DeliveryObjectRef {
    DeliveryObjectRef {
        cluster: cluster.to_string(),
        api_version: Some(target.api_version.clone()),
        kind: target.kind.clone(),
        namespace: Some(target.namespace.clone()),
        name: target.name.clone(),
        uid: Some(target.uid.clone()),
    }
}

impl Controller {
    pub(super) fn object(&self) -> &DeliveryObjectRef {
        match self {
            Self::Argo { object, .. } => object,
            Self::Flux(object) => &object.reference,
        }
    }

    fn metadata(&self) -> &ObjectMeta {
        match self {
            Self::Argo { app, .. } => &app.metadata,
            Self::Flux(object) => &object.metadata,
        }
    }

    /// The snapshot without its workloads and gaps.
    pub(super) fn snapshot(&self, read_at: String) -> RecoverySnapshot {
        let metadata = self.metadata();
        let snapshot = RecoverySnapshot {
            read_at,
            provider: DeliveryProvider::Flux,
            controller: self.object().clone(),
            resource_version: metadata.resource_version.clone().unwrap_or_default(),
            generation: metadata.generation,
            observed_generation: None,
            operation: RecoveryOperationMark::default(),
            reconciled_at: None,
            applied_revisions: Vec::new(),
            workloads: Vec::new(),
            gaps: Vec::new(),
        };
        match self {
            Self::Argo { object, app } => {
                let report = Report::new(&object.cluster, app);
                let owned = |pointer| report.text(pointer).map(str::to_string);
                RecoverySnapshot {
                    provider: DeliveryProvider::Argo,
                    operation: RecoveryOperationMark {
                        id: owned("/status/operationState/startedAt"),
                        phase: owned("/status/operationState/phase"),
                    },
                    reconciled_at: owned("/status/reconciledAt"),
                    applied_revisions: report
                        .slots(DeliveryRevisionRole::Applied)
                        .into_iter()
                        .map(|revision| revision.unwrap_or_default().to_string())
                        .collect(),
                    ..snapshot
                }
            }
            Self::Flux(object) => RecoverySnapshot {
                observed_generation: at(&object.data, "/status/observedGeneration")
                    .and_then(Value::as_i64),
                operation: RecoveryOperationMark {
                    id: flux::last_handled(object),
                    phase: None,
                },
                applied_revisions: flux::applied_revision(object, None)
                    .map(|(revision, _)| revision)
                    .into_iter()
                    .collect(),
                ..snapshot
            },
        }
    }

    pub(super) fn operation(&self, request: &RecoveryRequest) -> Operation {
        match self {
            Self::Argo { object, app } => {
                argo::operation(request, &Report::new(&object.cluster, app))
            }
            Self::Flux(object) => flux::operation(request, object),
        }
    }

    pub(super) fn managed(&self) -> Managed {
        match self {
            Self::Argo { object, app } => managed_by_argo(&Report::new(&object.cluster, app)),
            Self::Flux(object) if flux::is_source(&object.reference.kind) => Managed::default(),
            Self::Flux(object) => {
                let mut gaps = Vec::new();
                let destination = destination(object);
                let inventory = Inventory::read(object, &destination, &mut gaps);
                Managed {
                    workloads: inventory.workloads,
                    complete: inventory.complete,
                    remote: destination.state != DeliveryDestinationState::SameCluster,
                    gaps,
                }
            }
        }
    }

    /// Leaves only the workloads that the operation was about. A selective sync names them.
    pub(super) fn keep_covered(&self, managed: &mut Managed) {
        if let Self::Argo { object, app } = self {
            let report = Report::new(&object.cluster, app);
            managed
                .workloads
                .retain(|workload| argo::covers(&report, workload));
        }
    }

    pub(super) fn mark_untouched(&self, request: &RecoveryRequest, observed: &mut [Observed]) {
        if let Self::Argo { object, app } = self {
            argo::mark_untouched(request, &Report::new(&object.cluster, app), observed);
        }
    }
}

fn managed_by_argo(report: &Report<'_>) -> Managed {
    let name = title(&report.object);
    let gap = |reason, message| DeliveryGap {
        reason,
        message,
        object: Some(report.object.clone()),
    };
    let destination = report.destination();
    if destination.state != DeliveryDestinationState::SameCluster {
        return Managed {
            remote: true,
            gaps: vec![gap(
                DeliveryGapReason::NotReported,
                format!(
                    "{name} deploys to {}, which no verified context maps to, so its workloads were not read.",
                    destination.label
                ),
            )],
            ..Managed::default()
        };
    }
    let mut managed = Managed {
        workloads: report.managed_workloads(),
        ..Managed::default()
    };
    // The comparison is what lists the resources, and it runs after the sync. Until then the
    // result of the sync is the only report of a workload that it created.
    if !argo::compared_since_operation(report) {
        for resource in items(report.data(), "/status/operationState/syncResult/resources") {
            let hook = text(resource, "/hookType").is_some();
            let pruned = text(resource, "/status") == Some("Pruned");
            if let Some(object) = report.resource_ref(resource)
                && !hook
                && !pruned
                && is_apps_or_pod(&object)
                && !managed
                    .workloads
                    .iter()
                    .any(|known| same_object(known, &object))
            {
                managed.workloads.push(object);
            }
        }
    }
    if report.compared_to_older_spec() {
        managed.gaps.push(gap(
            DeliveryGapReason::Unavailable,
            format!("The list of resources Argo CD reports is for an earlier spec of {name}."),
        ));
    } else if matches!(
        report.text("/status/sync/status"),
        Some("Synced" | "OutOfSync")
    ) {
        managed.complete = true;
    } else {
        managed.gaps.push(gap(
            DeliveryGapReason::NotReported,
            format!("Argo CD reports no finished comparison of {name}, so its list of resources can be incomplete."),
        ));
    }
    managed
}

fn is_apps_or_pod(object: &DeliveryObjectRef) -> bool {
    let group = object
        .api_version
        .as_deref()
        .and_then(|version| version.split_once('/'))
        .map_or("", |(group, _)| group);
    is_workload(&object.kind) && group == if object.kind == "Pod" { "" } else { "apps" }
}
