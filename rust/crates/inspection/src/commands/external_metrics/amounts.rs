//! What the target's Pods request and may use today, for the lines beside their history.

use super::pods::PodRow;
use crate::commands::capacity_chain::limits_as_requests;
use crate::commands::quantity::Quantity;
use crate::commands::resources::workload_diagnosis::{requests::pod_requests, scheduling};
use crate::models::MetricTemplate;
use k8s_openapi::api::core::v1::{PodSpec, ResourceRequirements};

/// A sum over every Pod of the target, in cores or bytes. `None` when a container has no value.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Bounds {
    pub request: Option<f64>,
    pub limit: Option<f64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct TargetAmounts {
    pub cpu: Bounds,
    pub memory: Bounds,
}

impl TargetAmounts {
    /// A finished Pod holds nothing, so it does not count.
    pub fn of(pods: &[PodRow]) -> Self {
        let requests: Vec<PodSpec> = pods
            .iter()
            .filter(|pod| {
                let phase = pod.status.as_ref().and_then(|status| status.phase.as_ref());
                !matches!(phase.map(String::as_str), Some("Succeeded" | "Failed"))
            })
            .map(|pod| pod.spec.clone().unwrap_or_default())
            .collect();
        let limits: Vec<PodSpec> = requests.iter().map(limits_as_requests).collect();
        let bounds = |resource| Bounds {
            request: total(&requests, resource),
            limit: total(&limits, resource),
        };
        Self {
            cpu: bounds("cpu"),
            memory: bounds("memory"),
        }
    }

    pub fn for_template(&self, template: MetricTemplate) -> Bounds {
        match template {
            MetricTemplate::CpuUsage => self.cpu,
            MetricTemplate::MemoryWorkingSet => self.memory,
            MetricTemplate::CpuThrottling | MetricTemplate::OomKills | MetricTemplate::Restarts => {
                Bounds::default()
            }
        }
    }
}

fn total(specs: &[PodSpec], resource: &str) -> Option<f64> {
    if specs.is_empty() {
        return None;
    }
    let mut sum = Quantity::default();
    for spec in specs {
        if !is_complete(spec, resource) {
            return None;
        }
        let requests = pod_requests(&scheduling::request_spec(spec).ok()?)?;
        sum = sum + *requests.amounts.get(resource)?;
    }
    Some(sum.nanos() as f64 / 1e9)
}

/// `pod_requests` counts a missing value as zero. Like the kubelet, which limits a Pod only when
/// every container has a limit, this includes init containers and reads zero as no value.
fn is_complete(spec: &PodSpec, resource: &str) -> bool {
    let declares = |resources: Option<&ResourceRequirements>| {
        resources
            .and_then(|resources| resources.requests.as_ref()?.get(resource))
            .and_then(|amount| Quantity::parse(&amount.0))
            .is_some_and(|amount| !amount.is_zero())
    };
    declares(spec.resources.as_ref())
        || spec
            .containers
            .iter()
            .chain(spec.init_containers.iter().flatten())
            .all(|container| declares(container.resources.as_ref()))
}
