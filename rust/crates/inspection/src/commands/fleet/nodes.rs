//! Node state and pressure, and Pod requests against allocatable.

use super::reads::{Format, Kind, Listing, Query, Reader, coverage};
use crate::commands::quantity::Quantity;
use crate::commands::resources::workload_diagnosis::requests::{
    RequestSpec, display, pod_requests,
};
use crate::models::{
    AppError, FleetArea, FleetCoverage, FleetFinding, FleetFindingKind, FleetGap, FleetGapReason,
    FleetNodeResource, FleetNodes, FleetSeverity, FleetVersionCount,
};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use kube::api::ListParams;
use kubecove_kube::commands::list_projection;
use serde::Deserialize;
use std::collections::BTreeMap;

const MAX_NODES: usize = 5_000;
const MAX_PODS: usize = 50_000;
const RESOURCES: [&str; 2] = ["cpu", "memory"];
const PRESSURES: [(&str, &str); 3] = [
    ("MemoryPressure", "memory"),
    ("DiskPressure", "disk"),
    ("PIDPressure", "PID"),
];

#[derive(Clone, Deserialize)]
struct NodeRow {
    #[serde(default, deserialize_with = "list_projection::metadata")]
    metadata: ObjectMeta,
    #[serde(default)]
    spec: NodeSpec,
    #[serde(default)]
    status: NodeStatus,
}

#[derive(Clone, Default, Deserialize)]
#[serde(default)]
struct NodeSpec {
    unschedulable: Option<bool>,
}

#[derive(Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct NodeStatus {
    allocatable: BTreeMap<String, String>,
    conditions: Vec<Condition>,
    node_info: NodeInfo,
}

#[derive(Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct NodeInfo {
    kubelet_version: String,
}

#[derive(Clone, Deserialize)]
struct Condition {
    #[serde(rename = "type")]
    type_: String,
    status: String,
}

#[derive(Clone, Deserialize)]
struct PodRow {
    #[serde(default)]
    spec: RequestSpec,
}

pub(super) struct Nodes {
    pub summary: Option<FleetNodes>,
    pub findings: Vec<FleetFinding>,
    pub coverage: [FleetCoverage; 2],
    pub gaps: Vec<FleetGap>,
}

impl NodeRow {
    fn reports(&self, condition: &str) -> bool {
        self.status
            .conditions
            .iter()
            .any(|own| own.type_ == condition && own.status == "True")
    }

    fn pressures(&self) -> Vec<&'static str> {
        PRESSURES
            .iter()
            .filter(|(condition, _)| self.reports(condition))
            .map(|(_, name)| *name)
            .collect()
    }
}

pub(super) async fn read(reader: &Reader) -> Result<Nodes, AppError> {
    let node = Kind::new("", "v1", "Node", "nodes", false);
    let pod = Kind::new("", "v1", "Pod", "pods", true);
    // Finished Pods hold no requests, and an unassigned Pod holds none on any Node.
    let assigned = "spec.nodeName!=,status.phase!=Succeeded,status.phase!=Failed";
    let (nodes, pods) = futures_util::try_join!(
        reader.list::<NodeRow>(Query {
            area: FleetArea::Nodes,
            kind: &node,
            format: Format::Object,
            params: ListParams::default(),
            max: MAX_NODES,
            by_namespace: false,
        }),
        // A sum over some namespaces says nothing about the Nodes, so only the whole list counts.
        reader.list::<PodRow>(Query {
            area: FleetArea::Requests,
            kind: &pod,
            format: Format::Object,
            params: ListParams::default().fields(assigned),
            max: MAX_PODS,
            by_namespace: false,
        }),
    )?;
    Ok(project(reader, &node, nodes, pods))
}

/// Requests of `RESOURCES` over every Pod. `None` when an amount could not be parsed.
fn requested(pods: &[PodRow]) -> Option<[Quantity; 2]> {
    let mut total = [Quantity::default(); 2];
    for pod in pods {
        let requests = pod_requests(&pod.spec)?;
        for (sum, resource) in total.iter_mut().zip(RESOURCES) {
            let own = requests.amounts.get(resource).copied().unwrap_or_default();
            *sum = *sum + own;
        }
    }
    Some(total)
}

fn allocatable(nodes: &[NodeRow], resource: &str) -> Option<Quantity> {
    nodes.iter().try_fold(Quantity::default(), |sum, node| {
        let text = node.status.allocatable.get(resource)?;
        Some(sum + Quantity::parse(text)?)
    })
}

fn unreadable(area: FleetArea, permission: &str, message: &str) -> FleetGap {
    FleetGap {
        area,
        permission: permission.into(),
        namespace: None,
        reason: FleetGapReason::Unreadable,
        message: message.into(),
    }
}

fn project(
    reader: &Reader,
    kind: &Kind,
    mut nodes: Listing<NodeRow>,
    mut pods: Listing<PodRow>,
) -> Nodes {
    let requests = pods.complete().then(|| requested(&pods.items));
    if requests == Some(None) {
        pods.gaps.push(unreadable(
            FleetArea::Requests,
            "list pods",
            "A Pod requests an amount that could not be parsed, so requests are not summed.",
        ));
    }
    let requests = requests.flatten();
    let mut resources = Vec::new();
    // Requests cover every Node, so allocatable must too.
    if nodes.complete() && !nodes.items.is_empty() {
        for (index, resource) in RESOURCES.into_iter().enumerate() {
            let Some(allocatable) = allocatable(&nodes.items, resource) else {
                nodes.gaps.push(unreadable(
                    FleetArea::Nodes,
                    "list nodes",
                    &format!("A Node reports no readable allocatable {resource}."),
                ));
                continue;
            };
            let requested = requests.map(|sums| sums[index]);
            resources.push(FleetNodeResource {
                resource: resource.into(),
                allocatable: display(resource, allocatable),
                requested: requested.map(|amount| display(resource, amount)),
                requested_percent: requested
                    .and_then(|amount| amount.millionths_of(allocatable))
                    .and_then(|share| u32::try_from(share / 10_000).ok()),
            });
        }
    }

    let mut kubelets: BTreeMap<&str, usize> = BTreeMap::new();
    let (mut ready, mut cordoned, mut under_pressure) = (0, 0, 0);
    let mut findings = Vec::new();
    for node in &nodes.items {
        let version = node.status.node_info.kubelet_version.as_str();
        if !version.is_empty() {
            *kubelets.entry(version).or_default() += 1;
        }
        cordoned += usize::from(node.spec.unschedulable == Some(true));
        let mut find = |finding_kind, severity, message| {
            findings.push(FleetFinding {
                kind: finding_kind,
                severity,
                object: reader.object(kind, &node.metadata),
                owner: None,
                message,
            });
        };
        if node.reports("Ready") {
            ready += 1;
        } else {
            find(
                FleetFindingKind::NodeNotReady,
                FleetSeverity::Critical,
                "The Node is not ready.".to_owned(),
            );
        }
        let pressures = node.pressures();
        if !pressures.is_empty() {
            under_pressure += 1;
            find(
                FleetFindingKind::NodePressure,
                FleetSeverity::Warning,
                format!("The Node reports {} pressure.", pressures.join(" and ")),
            );
        }
    }
    let kubelet_versions = kubelets
        .into_iter()
        .map(|(version, count)| FleetVersionCount {
            version: version.to_owned(),
            count,
        })
        .collect();
    let states = [
        coverage(FleetArea::Nodes, &[(nodes.state(), nodes.items.len())]),
        coverage(FleetArea::Requests, &[(pods.state(), pods.items.len())]),
    ];
    let summary = states[0].known.map(|total| FleetNodes {
        total,
        ready,
        cordoned,
        under_pressure,
        kubelet_versions,
        resources,
    });
    let mut gaps = nodes.gaps;
    gaps.extend(pods.gaps);
    Nodes {
        summary,
        findings,
        coverage: states,
        gaps,
    }
}
