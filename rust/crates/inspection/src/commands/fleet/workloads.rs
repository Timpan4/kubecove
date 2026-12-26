//! Deployments, `StatefulSets` and `DaemonSets`: their replicas, and the add-ons among them.
//! It keeps names, counts and image versions, never environment or arguments.

use super::add_ons;
use super::reads::{Format, Kind, Listing, Query, Reader, coverage, owner};
use crate::models::{
    AppError, FleetAddOn, FleetArea, FleetCoverage, FleetFinding, FleetFindingKind, FleetGap,
    FleetSeverity, FleetWorkload, FleetWorkloadCounts, FleetWorkloadState,
};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use kube::api::ListParams;
use kubecove_kube::commands::list_projection;
use serde::Deserialize;

const MAX_WORKLOADS: usize = 10_000;
const VERSION_LABEL: &str = "app.kubernetes.io/version";

#[derive(Clone, Deserialize)]
struct Row {
    #[serde(default, deserialize_with = "list_projection::metadata")]
    metadata: ObjectMeta,
    #[serde(default)]
    spec: Spec,
    #[serde(default)]
    status: Status,
}

#[derive(Clone, Default, Deserialize)]
#[serde(default)]
struct Spec {
    replicas: Option<i32>,
    template: Template,
}

#[derive(Clone, Default, Deserialize)]
#[serde(default)]
struct Template {
    spec: PodSpec,
}

#[derive(Clone, Default, Deserialize)]
#[serde(default)]
struct PodSpec {
    containers: Vec<Container>,
}

#[derive(Clone, Default, Deserialize)]
#[serde(default)]
struct Container {
    image: Option<String>,
}

#[derive(Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Status {
    observed_generation: Option<i64>,
    available_replicas: Option<i32>,
    desired_number_scheduled: Option<i32>,
    number_available: Option<i32>,
}

pub(super) struct Workloads {
    pub counts: FleetWorkloadCounts,
    pub add_ons: Vec<FleetAddOn>,
    pub findings: Vec<FleetFinding>,
    pub coverage: FleetCoverage,
    pub gaps: Vec<FleetGap>,
}

/// Available and desired Pods, and what they establish.
fn replicas(kind: &str, row: &Row) -> (i32, i32, FleetWorkloadState) {
    let daemon_set = kind == "DaemonSet";
    let (available, desired) = if daemon_set {
        (
            row.status.number_available,
            row.status.desired_number_scheduled.unwrap_or(0),
        )
    } else {
        (
            row.status.available_replicas,
            row.spec.replicas.unwrap_or(1),
        )
    };
    let available = available.unwrap_or(0);
    let state = if row.status.observed_generation < row.metadata.generation {
        // The counts describe an older spec.
        FleetWorkloadState::Unknown
    } else if desired == 0 && !daemon_set {
        FleetWorkloadState::ScaledToZero
    } else if available < desired {
        FleetWorkloadState::Unavailable
    } else {
        FleetWorkloadState::Available
    };
    (available, desired, state)
}

pub(super) async fn read(reader: &Reader) -> Result<Workloads, AppError> {
    let kinds = [
        ("Deployment", "deployments"),
        ("StatefulSet", "statefulsets"),
        ("DaemonSet", "daemonsets"),
    ]
    .map(|(kind, plural)| Kind::new("apps", "v1", kind, plural, true));
    let query = |kind| Query {
        area: FleetArea::Workloads,
        kind,
        format: Format::Object,
        params: ListParams::default(),
        max: MAX_WORKLOADS,
        by_namespace: true,
    };
    let [deployments, stateful_sets, daemon_sets] = &kinds;
    let (deployments, stateful_sets, daemon_sets) = futures_util::try_join!(
        reader.list::<Row>(query(deployments)),
        reader.list::<Row>(query(stateful_sets)),
        reader.list::<Row>(query(daemon_sets)),
    )?;
    Ok(project(
        reader,
        kinds.iter().zip([deployments, stateful_sets, daemon_sets]),
    ))
}

fn project<'a>(
    reader: &Reader,
    lists: impl Iterator<Item = (&'a Kind, Listing<Row>)>,
) -> Workloads {
    let mut counts = FleetWorkloadCounts::default();
    let (mut add_ons, mut findings, mut gaps) = (Vec::new(), Vec::new(), Vec::new());
    let mut states = Vec::new();
    for (kind, list) in lists {
        states.push((list.state(), list.items.len()));
        gaps.extend(list.gaps);
        for row in &list.items {
            let (available, desired, state) = replicas(&kind.resource.kind, row);
            match state {
                FleetWorkloadState::Available => counts.available += 1,
                FleetWorkloadState::Unavailable => counts.unavailable += 1,
                FleetWorkloadState::ScaledToZero => counts.scaled_to_zero += 1,
                FleetWorkloadState::Unknown => counts.unknown += 1,
            }
            let images = row.spec.template.spec.containers.iter();
            let label = row.metadata.labels.as_ref();
            let add_on = add_ons::recognize(
                images.filter_map(|container| container.image.as_deref()),
                label
                    .and_then(|labels| labels.get(VERSION_LABEL))
                    .map(String::as_str),
            );
            if add_on.is_none() && state != FleetWorkloadState::Unavailable {
                continue;
            }
            let workload = FleetWorkload {
                object: reader.object(kind, &row.metadata),
                owner: owner(&row.metadata),
                available,
                desired,
                state,
            };
            if state == FleetWorkloadState::Unavailable {
                findings.push(finding(&workload));
            }
            if let Some(found) = add_on {
                add_ons.push(FleetAddOn {
                    id: found.id.to_owned(),
                    name: found.name.to_owned(),
                    version: found.version,
                    version_source: found.source,
                    workload,
                });
            }
        }
    }
    add_ons.sort_by(|left, right| left.id.cmp(&right.id));
    // Workloads without any available Pod first.
    findings.sort_by_key(|finding| finding.severity);
    Workloads {
        counts,
        add_ons,
        findings,
        coverage: coverage(FleetArea::Workloads, &states),
        gaps,
    }
}

fn finding(workload: &FleetWorkload) -> FleetFinding {
    let unit = if workload.object.kind == "DaemonSet" {
        "Pods"
    } else {
        "replicas"
    };
    FleetFinding {
        kind: FleetFindingKind::WorkloadUnavailable,
        severity: if workload.available == 0 {
            FleetSeverity::Critical
        } else {
            FleetSeverity::Warning
        },
        object: workload.object.clone(),
        owner: workload.owner.clone(),
        message: format!(
            "{} of {} {unit} are available.",
            workload.available, workload.desired
        ),
    }
}
