//! The controllers above an object, because `OpenCost` reports cost for workloads and not for Pods.

use crate::commands::helpers::validate_path_segment;
use crate::commands::resources::workload_diagnosis::{self, Reads};
use crate::models::{AppError, CostWorkload, MetricTarget};
use k8s_openapi::api::{apps::v1::ReplicaSet, batch::v1::Job, core::v1::Pod};
use kube::Client;

#[derive(Default)]
pub(super) struct Owners {
    /// Nearest first.
    pub chain: Vec<CostWorkload>,
    /// Why `chain` can miss the workload at its end.
    pub message: Option<String>,
}

/// Follows controller references by UID, and never guesses a Deployment from a name. A refused read
/// is told in `message` and does not end the request.
pub(super) async fn read(
    client: Client,
    cluster_context: &str,
    target: &MetricTarget,
) -> Result<Owners, AppError> {
    validate_path_segment(&target.namespace, "namespace")?;
    validate_path_segment(&target.name, "name")?;
    let mut reads = Reads {
        client,
        cluster: cluster_context.to_owned(),
        namespace: target.namespace.clone(),
        gaps: Vec::new(),
    };
    let name = target.name.as_str();
    let object = match target.kind.as_str() {
        "Pod" => {
            let read = reads.api::<Pod>().get_metadata(name).await;
            read.map(|object| object.metadata)
        }
        "ReplicaSet" => {
            let read = reads.api::<ReplicaSet>().get_metadata(name).await;
            read.map(|object| object.metadata)
        }
        "Job" => {
            let read = reads.api::<Job>().get_metadata(name).await;
            read.map(|object| object.metadata)
        }
        _ => return Ok(Owners::default()),
    };
    let chain = match object {
        Ok(metadata) => workload_diagnosis::owners(&mut reads, &metadata).await?,
        Err(error) => {
            reads.failed(error, &format!("{} {name}", target.kind), None)?;
            Vec::new()
        }
    };
    let gaps: Vec<_> = reads.gaps.into_iter().map(|gap| gap.message).collect();
    Ok(Owners {
        chain: chain
            .into_iter()
            .map(|owner| CostWorkload {
                kind: owner.kind,
                name: owner.name,
            })
            .collect(),
        message: (!gaps.is_empty()).then(|| gaps.join(" ")),
    })
}
