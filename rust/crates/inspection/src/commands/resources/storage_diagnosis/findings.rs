//! The causes a storage diagnosis can name, each with the object to open next.
use super::explain::{
    ClassEvidence, Evidence, amount, binding_mode, claim_reference, phase, read_class_object,
    resize_status, selected_node, storage, volume_name, volume_object,
};
use crate::models::{
    StorageBinding, StorageEvent, StorageFinding, StorageObject, StorageReadState, StorageSeverity,
    redact_sensitive_detail,
};
use k8s_openapi::api::storage::v1::StorageClass;

const NO_PROVISIONER: &str = "kubernetes.io/no-provisioner";

pub(super) fn finding(
    severity: StorageSeverity,
    title: impl Into<String>,
    detail: impl Into<String>,
    next: Option<StorageObject>,
) -> StorageFinding {
    StorageFinding {
        severity,
        title: title.into(),
        detail: detail.into(),
        next,
    }
}

pub(super) fn binding_finding(
    evidence: &Evidence,
    binding: StorageBinding,
) -> Option<StorageFinding> {
    let name = volume_name(evidence.claim)?;
    let volume = evidence.volume.and_then(|read| read.as_ref().ok());
    let uid = evidence.claim.metadata.uid.as_deref().unwrap_or("unknown");
    match binding {
        StorageBinding::Mismatch => Some(finding(
            StorageSeverity::Error,
            "The volume belongs to another claim",
            format!(
                "PersistentVolume {name} has claimRef {}. This claim has UID {uid}, so they are not bound to each other.",
                volume.map_or_default(claim_reference)
            ),
            volume.map(volume_object),
        )),
        StorageBinding::VolumeMissing => Some(finding(
            StorageSeverity::Error,
            "The named volume does not exist",
            format!("The claim names PersistentVolume {name}, which is not in the cluster."),
            None,
        )),
        StorageBinding::Unclaimed | StorageBinding::Reserved
            if phase(evidence.claim) == Some("Bound") =>
        {
            Some(finding(
                StorageSeverity::Warning,
                "The volume does not confirm the binding",
                format!(
                    "The claim reports Bound, but the claimRef of PersistentVolume {name} is {}.",
                    volume.map_or_default(claim_reference)
                ),
                volume.map(volume_object),
            ))
        }
        _ => None,
    }
}

pub(super) fn lost(evidence: &Evidence) -> StorageFinding {
    let volume = evidence.volume.and_then(|read| read.as_ref().ok());
    let cause = match (volume_name(evidence.claim), evidence.volume) {
        (None, _) => "It no longer names a PersistentVolume.".to_owned(),
        (Some(name), Some(Err(StorageReadState::Missing))) => {
            format!("Its PersistentVolume {name} does not exist.")
        }
        (Some(name), Some(Ok(_))) => {
            format!("PersistentVolume {name} exists. Check its claimRef and phase.")
        }
        (Some(name), _) => format!(
            "PersistentVolume {name} could not be read, so whether it still exists is unknown."
        ),
    };
    finding(
        StorageSeverity::Error,
        "The claim lost its volume",
        format!("{cause} Kubernetes does not bind a Lost claim again."),
        volume.map(volume_object),
    )
}

/// The newest claim Event with one of `reasons`.
fn claim_event<'a>(evidence: &'a Evidence, reasons: &[&str]) -> Option<&'a StorageEvent> {
    evidence.events.iter().find(|item| {
        item.object.kind == "PersistentVolumeClaim" && reasons.contains(&item.event.reason.as_str())
    })
}

fn quote(event: &StorageEvent) -> String {
    format!(
        "{}: {} (last seen {})",
        event.event.source, event.event.message, event.event.last_seen
    )
}

pub(super) fn pending(
    evidence: &Evidence,
    binding: StorageBinding,
    findings: &mut Vec<StorageFinding>,
) {
    if let Some(name) = volume_name(evidence.claim) {
        // A mismatch or a missing volume is already explained.
        let (severity, detail, next) = match (binding, evidence.volume) {
            (StorageBinding::Unverified, _) => (
                StorageSeverity::Warning,
                format!("The claim names PersistentVolume {name}, which could not be verified."),
                None,
            ),
            (StorageBinding::Mismatch | StorageBinding::VolumeMissing, _) => return,
            (_, Some(Ok(volume))) => (
                StorageSeverity::Info,
                format!("The claim names PersistentVolume {name}, but binding has not completed."),
                Some(volume_object(volume)),
            ),
            _ => return,
        };
        findings.push(finding(
            severity,
            "Waiting for the named volume",
            detail,
            next,
        ));
        return;
    }

    let before = findings.len();
    let class = match evidence.class {
        ClassEvidence::Named {
            read: Ok(class), ..
        } => Some(class),
        ClassEvidence::Named {
            name,
            read: Err(StorageReadState::Missing),
        } => {
            findings.push(finding(
                StorageSeverity::Error,
                "The StorageClass does not exist",
                format!("No StorageClass named {name} exists, so nothing can provision a volume. Only an existing PersistentVolume with that class name can bind."),
                None,
            ));
            None
        }
        ClassEvidence::Unset(Some(Ok(None))) => {
            findings.push(finding(
                StorageSeverity::Warning,
                "No default StorageClass",
                "The claim sets no StorageClass and the cluster has no default, so nothing provisions a volume.",
                None,
            ));
            None
        }
        ClassEvidence::Unset(Some(Ok(Some(class)))) => {
            let next = read_class_object(class);
            findings.push(finding(
                StorageSeverity::Info,
                "Waiting for the default StorageClass",
                format!(
                    "The claim sets no StorageClass. Kubernetes should assign the default, {}.",
                    next.name
                ),
                Some(next),
            ));
            None
        }
        _ => None,
    };
    let failed = claim_event(evidence, &["ProvisioningFailed", "ProvisioningSucceeded"])
        .filter(|item| item.event.reason == "ProvisioningFailed");
    if let Some(event) = failed {
        findings.push(finding(
            StorageSeverity::Error,
            "Provisioning failed",
            quote(event),
            class.map(read_class_object),
        ));
    }
    let unmatched = claim_event(evidence, &["FailedBinding"]);
    if let Some(event) = unmatched {
        findings.push(finding(
            StorageSeverity::Warning,
            "No matching volume",
            quote(event),
            class.map(read_class_object),
        ));
    }
    let static_only = matches!(evidence.class, ClassEvidence::Disabled)
        || class.is_some_and(|class| class.provisioner == NO_PROVISIONER);
    if let Some(class) = class.filter(|class| binding_mode(class) == "WaitForFirstConsumer") {
        if let Some(found) = first_consumer(evidence, class, static_only, failed.is_some()) {
            findings.push(found);
        }
    } else if static_only && unmatched.is_none() {
        findings.push(finding(
            StorageSeverity::Warning,
            "Waiting for an existing volume",
            "This claim has no provisioner. It binds only when a PersistentVolume matches its class, size, access modes and selector.",
            class.map(read_class_object),
        ));
    } else if let Some(class) = class.filter(|_| failed.is_none() && !static_only) {
        findings.push(finding(
            StorageSeverity::Info,
            "Waiting for the provisioner",
            format!(
                "{} has not reported a volume for this claim.",
                class.provisioner
            ),
            Some(read_class_object(class)),
        ));
    }
    if findings.len() == before {
        findings.push(finding(
            StorageSeverity::Warning,
            "Pending for an unknown reason",
            "The evidence that would explain it could not be read. See Unknown.",
            None,
        ));
    }
}

fn first_consumer(
    evidence: &Evidence,
    class: &StorageClass,
    static_only: bool,
    failed: bool,
) -> Option<StorageFinding> {
    let next = read_class_object(class);
    if let Some(node) = selected_node(evidence.claim) {
        return (!failed).then(|| {
            finding(
                StorageSeverity::Info,
                "Waiting for a volume on the selected node",
                format!(
                    "The scheduler selected node {node}. {} has not reported a volume yet.",
                    class.provisioner
                ),
                Some(next),
            )
        });
    }
    let existing = if static_only {
        " This class has no provisioner, so a matching PersistentVolume must already exist."
    } else {
        ""
    };
    if let Some(pod) = evidence.consumers.active().next() {
        let name = &pod.object.name;
        let detail = if let Some(node) = &pod.node {
            format!(
                "Pod {name} is assigned to node {node}, but the claim has no selected node. A Pod that sets spec.nodeName skips the scheduler, which starts the binding."
            )
        } else {
            let refusal = evidence
                .events
                .iter()
                .find(|item| item.object == pod.object && item.event.reason == "FailedScheduling");
            match refusal {
                Some(event) => format!("Pod {name} is not scheduled. {}", quote(event)),
                None => format!(
                    "StorageClass {} binds when Pod {name} is scheduled.",
                    next.name
                ),
            }
        };
        return Some(finding(
            StorageSeverity::Warning,
            "Waiting for a Pod to be scheduled",
            format!("{detail}{existing}"),
            Some(pod.object.clone()),
        ));
    }
    Some(if evidence.consumers.state == StorageReadState::Read {
        finding(
            StorageSeverity::Info,
            "Waiting for a first consumer",
            format!(
                "StorageClass {} binds only when a Pod uses the claim. No running or pending Pod does.{existing}",
                next.name
            ),
            Some(next),
        )
    } else {
        finding(
            StorageSeverity::Warning,
            "Waiting for a first consumer",
            format!(
                "StorageClass {} binds only when a Pod uses the claim. Whether one does is unknown.{existing}",
                next.name
            ),
            Some(next),
        )
    })
}

pub(super) fn resize(evidence: &Evidence, findings: &mut Vec<StorageFinding>) {
    let Some(status) = evidence.claim.status.as_ref() else {
        return;
    };
    let before = findings.len();
    for condition in status
        .conditions
        .iter()
        .flatten()
        .filter(|condition| condition.status == "True")
    {
        let message = condition
            .message
            .as_deref()
            .filter(|message| !message.is_empty())
            .map_or_default(|message| format!(" {}", redact_sensitive_detail(message)));
        let pod = evidence
            .consumers
            .active()
            .next()
            .map(|pod| pod.object.clone());
        let (severity, title, detail, next) = match condition.type_.as_str() {
            "ControllerResizeError" | "NodeResizeError" => (
                StorageSeverity::Error,
                "Resize failed",
                "The storage driver reported an error while resizing the volume.",
                if condition.type_ == "NodeResizeError" {
                    pod
                } else {
                    None
                },
            ),
            "FileSystemResizePending" => (
                StorageSeverity::Warning,
                "File system resize pending",
                "The volume was resized. Its file system grows when a Pod mounts it on a node.",
                pod,
            ),
            "Resizing" => (
                StorageSeverity::Info,
                "Resize in progress",
                "The storage driver is resizing the volume.",
                None,
            ),
            "ModifyVolumeError" => (
                StorageSeverity::Error,
                "Volume change failed",
                "The storage driver could not apply the requested volume attributes.",
                None,
            ),
            _ => continue,
        };
        findings.push(finding(severity, title, format!("{detail}{message}"), next));
    }
    if resize_status(evidence.claim).is_some_and(|status| status.ends_with("Infeasible")) {
        findings.push(finding(
            StorageSeverity::Error,
            "Resize cannot complete",
            "The storage driver reported the requested size as infeasible. Request a smaller size that is still above the actual capacity.",
            None,
        ));
    }
    let requested = evidence
        .claim
        .spec
        .as_ref()
        .and_then(|spec| spec.resources.as_ref())
        .and_then(|resources| storage(resources.requests.as_ref()));
    let actual = storage(status.capacity.as_ref());
    if findings.len() == before
        && phase(evidence.claim) == Some("Bound")
        && let (Some(requested), Some(actual)) = (requested, actual)
        && let (Some(wanted), Some(present)) = (amount(requested), amount(actual))
        && wanted > present
    {
        let refused = matches!(
            evidence.class,
            ClassEvidence::Named { read: Ok(class), .. } if class.allow_volume_expansion != Some(true)
        );
        findings.push(finding(
            StorageSeverity::Warning,
            "The volume is smaller than requested",
            format!(
                "The claim requests {requested} and has {actual}. {}",
                if refused {
                    "Its StorageClass does not allow expansion."
                } else {
                    "No resize condition is reported."
                }
            ),
            None,
        ));
    }
}

/// A generic ephemeral volume works only with a claim its own Pod controls.
pub(super) fn ephemeral_conflict(evidence: &Evidence) -> Option<StorageFinding> {
    let owner = evidence
        .claim
        .metadata
        .owner_references
        .iter()
        .flatten()
        .find(|owner| owner.controller == Some(true));
    let pod = evidence.consumers.items.iter().find(|pod| {
        pod.ephemeral
            && pod
                .object
                .uid
                .as_deref()
                .is_some_and(|uid| owner.is_none_or(|owner| owner.uid != uid))
    })?;
    Some(finding(
        StorageSeverity::Error,
        "The claim does not belong to its Pod",
        format!(
            "Pod {} expects to create this claim for an ephemeral volume, but the Pod does not control it. Kubernetes will not use it for that Pod.",
            pod.object.name
        ),
        Some(pod.object.clone()),
    ))
}
