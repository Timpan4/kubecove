//! Turns the objects that were read into facts, gaps and findings. Pure, so a
//! finding can only rest on evidence listed here.
use super::findings::{binding_finding, ephemeral_conflict, finding, lost, pending, resize};
use super::object;
use crate::models::{
    ResourceDetailRow, StorageBinding, StorageClaimDiagnosis, StorageConsumer, StorageEvent,
    StorageLink, StorageObject, StorageReadState, StorageSeverity, redact_sensitive_detail,
};
use k8s_openapi::api::core::v1::{PersistentVolume, PersistentVolumeClaim};
use k8s_openapi::api::storage::v1::StorageClass;
use k8s_openapi::apimachinery::pkg::api::resource::Quantity;
use std::collections::BTreeMap;

/// `Err` holds why the object was not read.
pub(super) type Outcome<T> = Result<T, StorageReadState>;

const CLASS_ANNOTATION: &str = "volume.beta.kubernetes.io/storage-class";
const SELECTED_NODE: &str = "volume.kubernetes.io/selected-node";
const NOT_REPORTED: &str = "Not reported";

pub(super) enum ClassEvidence {
    Named {
        name: String,
        read: Outcome<StorageClass>,
    },
    /// `storageClassName: ""` turns dynamic provisioning off for the claim.
    Disabled,
    /// No class is set. Holds the cluster's default when the claim waits for one.
    Unset(Option<Outcome<Option<StorageClass>>>),
}

pub(super) struct Consumers {
    pub items: Vec<StorageConsumer>,
    pub state: StorageReadState,
}

impl Consumers {
    /// Pods that have not finished, which can still trigger binding or a mount.
    pub(super) fn active(&self) -> impl Iterator<Item = &StorageConsumer> {
        self.items
            .iter()
            .filter(|pod| !matches!(pod.phase.as_deref(), Some("Succeeded" | "Failed")))
    }
}

pub(super) struct Evidence<'a> {
    pub claim: &'a PersistentVolumeClaim,
    pub volume: Option<&'a Outcome<PersistentVolume>>,
    pub class: &'a ClassEvidence,
    pub consumers: Consumers,
    pub events: Vec<StorageEvent>,
    pub claim_events: StorageReadState,
    pub volume_events: Option<StorageReadState>,
    pub mount_events: StorageReadState,
}

pub(super) fn class_name(claim: &PersistentVolumeClaim) -> Option<&str> {
    let annotated = claim
        .metadata
        .annotations
        .as_ref()
        .and_then(|all| all.get(CLASS_ANNOTATION));
    annotated
        .or_else(|| claim.spec.as_ref()?.storage_class_name.as_ref())
        .map(String::as_str)
}

pub(super) fn volume_name(claim: &PersistentVolumeClaim) -> Option<&str> {
    let name = claim.spec.as_ref()?.volume_name.as_deref()?;
    (!name.is_empty()).then_some(name)
}

pub(super) fn phase(claim: &PersistentVolumeClaim) -> Option<&str> {
    claim.status.as_ref()?.phase.as_deref()
}

pub(super) fn claim_object(claim: &PersistentVolumeClaim) -> StorageObject {
    object(
        "v1",
        "PersistentVolumeClaim",
        claim.metadata.namespace.as_deref(),
        claim.metadata.name.as_deref().unwrap_or_default(),
        claim.metadata.uid.as_deref(),
    )
}

pub(super) fn volume_object(volume: &PersistentVolume) -> StorageObject {
    object(
        "v1",
        "PersistentVolume",
        None,
        volume.metadata.name.as_deref().unwrap_or_default(),
        volume.metadata.uid.as_deref(),
    )
}

pub(super) fn class_object(name: &str, uid: Option<&str>) -> StorageObject {
    object("storage.k8s.io/v1", "StorageClass", None, name, uid)
}

pub(super) fn read_class_object(class: &StorageClass) -> StorageObject {
    class_object(
        class.metadata.name.as_deref().unwrap_or_default(),
        class.metadata.uid.as_deref(),
    )
}

fn row(label: impl Into<String>, value: impl Into<String>) -> ResourceDetailRow {
    ResourceDetailRow {
        label: label.into(),
        value: value.into(),
    }
}

pub(super) fn storage(quantities: Option<&BTreeMap<String, Quantity>>) -> Option<&str> {
    Some(quantities?.get("storage")?.0.as_str())
}

fn modes(modes: Option<&Vec<String>>) -> String {
    match modes {
        Some(modes) if !modes.is_empty() => modes.join(", "),
        _ => NOT_REPORTED.into(),
    }
}

/// A Kubernetes quantity as a number, for comparing two capacities.
pub(super) fn amount(quantity: &str) -> Option<f64> {
    const SUFFIXES: [(&str, f64); 15] = [
        ("Ki", 1024.0),
        ("Mi", 1_048_576.0),
        ("Gi", 1_073_741_824.0),
        ("Ti", 1_099_511_627_776.0),
        ("Pi", 1_125_899_906_842_624.0),
        ("Ei", 1_152_921_504_606_846_976.0),
        ("n", 1e-9),
        ("u", 1e-6),
        ("m", 1e-3),
        ("k", 1e3),
        ("M", 1e6),
        ("G", 1e9),
        ("T", 1e12),
        ("P", 1e15),
        ("E", 1e18),
    ];
    let (number, scale) = SUFFIXES
        .iter()
        .find_map(|(suffix, scale)| Some((quantity.strip_suffix(suffix)?, *scale)))
        .unwrap_or((quantity, 1.0));
    let value = number.parse::<f64>().ok()? * scale;
    value.is_finite().then_some(value)
}

fn gap(state: StorageReadState, verb: &str, resource: &str) -> String {
    match state {
        StorageReadState::Denied => format!("Permission denied to {verb} {resource}."),
        StorageReadState::Missing => "It does not exist.".into(),
        StorageReadState::Truncated => {
            format!("Only part of the {resource} list was read.")
        }
        StorageReadState::Failed | StorageReadState::Read => {
            format!("Could not {verb} {resource}.")
        }
    }
}

fn binding(
    claim: &PersistentVolumeClaim,
    volume: Option<&Outcome<PersistentVolume>>,
) -> StorageBinding {
    let volume = match volume {
        None => return StorageBinding::Unbound,
        Some(Err(StorageReadState::Missing)) => return StorageBinding::VolumeMissing,
        Some(Err(_)) => return StorageBinding::Unverified,
        Some(Ok(volume)) => volume,
    };
    let Some(reference) = volume
        .spec
        .as_ref()
        .and_then(|spec| spec.claim_ref.as_ref())
    else {
        return StorageBinding::Unclaimed;
    };
    if reference.name != claim.metadata.name || reference.namespace != claim.metadata.namespace {
        return StorageBinding::Mismatch;
    }
    let uid = |value: &Option<String>| value.clone().filter(|uid| !uid.is_empty());
    match (uid(&reference.uid), uid(&claim.metadata.uid)) {
        (None, _) => StorageBinding::Reserved,
        (Some(_), None) => StorageBinding::Unverified,
        (Some(theirs), Some(ours)) if theirs == ours => StorageBinding::Verified,
        _ => StorageBinding::Mismatch,
    }
}

pub(super) fn claim_reference(volume: &PersistentVolume) -> String {
    let Some(reference) = volume
        .spec
        .as_ref()
        .and_then(|spec| spec.claim_ref.as_ref())
    else {
        return "None".into();
    };
    let part = |value: &Option<String>| {
        value
            .clone()
            .filter(|text| !text.is_empty())
            .unwrap_or_else(|| "not set".into())
    };
    format!(
        "{}/{} · UID {}",
        part(&reference.namespace),
        part(&reference.name),
        part(&reference.uid)
    )
}

fn configured(evidence: &Evidence) -> Vec<ResourceDetailRow> {
    let spec = evidence.claim.spec.as_ref();
    let requested = spec
        .and_then(|spec| spec.resources.as_ref())
        .and_then(|resources| storage(resources.requests.as_ref()));
    let class = match evidence.class {
        ClassEvidence::Named { name, .. } => name.as_str(),
        ClassEvidence::Disabled => "Empty (no dynamic provisioning)",
        ClassEvidence::Unset(_) => "Not set",
    };
    let mut rows = vec![
        row("Requested", requested.unwrap_or(NOT_REPORTED)),
        row(
            "Access modes",
            modes(spec.and_then(|spec| spec.access_modes.as_ref())),
        ),
        row(
            "Volume mode",
            spec.and_then(|spec| spec.volume_mode.as_deref())
                .unwrap_or(NOT_REPORTED),
        ),
        row("StorageClass", class),
        row(
            "Volume name",
            volume_name(evidence.claim).unwrap_or("Not set"),
        ),
    ];
    if spec.is_some_and(|spec| spec.selector.is_some()) {
        rows.push(row("Volume selector", "Set"));
    }
    if let ClassEvidence::Named {
        read: Ok(class), ..
    } = evidence.class
    {
        rows.push(row("Provisioner", &class.provisioner));
        rows.push(row("Binding mode", binding_mode(class)));
        rows.push(row(
            "Class reclaim policy",
            class.reclaim_policy.as_deref().unwrap_or("Delete"),
        ));
        rows.push(row(
            "Volume expansion",
            if class.allow_volume_expansion == Some(true) {
                "Allowed"
            } else {
                "Not allowed"
            },
        ));
    }
    if let Some(Ok(volume)) = evidence.volume {
        let spec = volume.spec.as_ref();
        rows.push(row("Volume claimRef", claim_reference(volume)));
        rows.push(row(
            "Volume reclaim policy",
            spec.and_then(|spec| spec.persistent_volume_reclaim_policy.as_deref())
                .unwrap_or(NOT_REPORTED),
        ));
        rows.push(row(
            "Volume capacity",
            storage(spec.and_then(|spec| spec.capacity.as_ref())).unwrap_or(NOT_REPORTED),
        ));
    }
    rows
}

pub(super) fn binding_mode(class: &StorageClass) -> &str {
    class.volume_binding_mode.as_deref().unwrap_or("Immediate")
}

pub(super) fn selected_node(claim: &PersistentVolumeClaim) -> Option<&str> {
    Some(
        claim
            .metadata
            .annotations
            .as_ref()?
            .get(SELECTED_NODE)?
            .as_str(),
    )
}

fn observed(evidence: &Evidence) -> Vec<ResourceDetailRow> {
    let status = evidence.claim.status.as_ref();
    let mut rows = vec![
        row("Phase", phase(evidence.claim).unwrap_or(NOT_REPORTED)),
        row(
            "Actual capacity",
            storage(status.and_then(|status| status.capacity.as_ref())).unwrap_or(NOT_REPORTED),
        ),
        row(
            "Actual access modes",
            modes(status.and_then(|status| status.access_modes.as_ref())),
        ),
    ];
    if let Some(node) = selected_node(evidence.claim) {
        rows.push(row("Selected node", node));
    }
    if let Some(resize) = resize_status(evidence.claim) {
        rows.push(row("Resize status", resize));
    }
    for condition in status
        .and_then(|status| status.conditions.as_ref())
        .into_iter()
        .flatten()
    {
        let text: Vec<_> = [
            Some(condition.status.as_str()),
            condition.reason.as_deref(),
            condition.message.as_deref(),
        ]
        .into_iter()
        .flatten()
        .filter(|part| !part.is_empty())
        .collect();
        rows.push(row(
            format!("Condition {}", condition.type_),
            redact_sensitive_detail(&text.join(" · ")),
        ));
    }
    if let Some(Ok(volume)) = evidence.volume {
        let status = volume.status.as_ref();
        rows.push(row(
            "Volume phase",
            status
                .and_then(|status| status.phase.as_deref())
                .unwrap_or(NOT_REPORTED),
        ));
        if let Some(message) = status
            .and_then(|status| status.message.as_deref())
            .filter(|message| !message.is_empty())
        {
            rows.push(row("Volume message", redact_sensitive_detail(message)));
        }
    }
    rows
}

pub(super) fn resize_status(claim: &PersistentVolumeClaim) -> Option<&str> {
    let statuses = claim
        .status
        .as_ref()?
        .allocated_resource_statuses
        .as_ref()?;
    Some(statuses.get("storage")?.as_str())
}

fn unknown(evidence: &Evidence) -> Vec<ResourceDetailRow> {
    let mut rows = Vec::new();
    if let (Some(name), Some(Err(state))) = (volume_name(evidence.claim), evidence.volume)
        && *state != StorageReadState::Missing
    {
        rows.push(row(
            format!("PersistentVolume {name}"),
            gap(*state, "get", "persistentvolumes"),
        ));
    }
    match evidence.class {
        ClassEvidence::Named {
            name,
            read: Err(state),
        } if *state != StorageReadState::Missing => {
            rows.push(row(
                format!("StorageClass {name}"),
                gap(*state, "get", "storageclasses"),
            ));
        }
        ClassEvidence::Unset(Some(Err(state))) => rows.push(row(
            "Default StorageClass",
            gap(*state, "list", "storageclasses"),
        )),
        _ => {}
    }
    unknown_consumers(&mut rows, evidence.consumers.state);
    unknown_events(&mut rows, "Claim Events", evidence.claim_events);
    if let Some(state) = evidence.volume_events {
        unknown_events(&mut rows, "Volume Events", state);
    }
    unknown_events(&mut rows, "Mount Events", evidence.mount_events);
    rows
}

fn unknown_events(rows: &mut Vec<ResourceDetailRow>, label: &str, state: StorageReadState) {
    if state != StorageReadState::Read {
        rows.push(row(label, gap(state, "list", "events")));
    }
}

fn unknown_consumers(rows: &mut Vec<ResourceDetailRow>, state: StorageReadState) {
    if state != StorageReadState::Read {
        rows.push(row("Pods using the claim", gap(state, "list", "pods")));
    }
}

pub(super) fn explain(evidence: Evidence) -> StorageClaimDiagnosis {
    let binding = binding(evidence.claim, evidence.volume);
    let phase = phase(evidence.claim);
    let mut findings = Vec::new();
    if phase == Some("Lost") {
        findings.push(lost(&evidence));
    }
    if !(phase == Some("Lost") && binding == StorageBinding::VolumeMissing) {
        findings.extend(binding_finding(&evidence, binding));
    }
    findings.extend(ephemeral_conflict(&evidence));
    if phase == Some("Pending") {
        pending(&evidence, binding, &mut findings);
    }
    resize(&evidence, &mut findings);
    if evidence.claim.metadata.deletion_timestamp.is_some() {
        findings.push(finding(
            StorageSeverity::Warning,
            "The claim is being deleted",
            "Kubernetes keeps a claim until no Pod uses it and its finalizers finish.",
            evidence
                .consumers
                .active()
                .next()
                .map(|pod| pod.object.clone()),
        ));
    }
    findings.sort_by_key(|item| match item.severity {
        StorageSeverity::Error => 0,
        StorageSeverity::Warning => 1,
        StorageSeverity::Info => 2,
    });
    let volume = volume_name(evidence.claim)
        .zip(evidence.volume)
        .map(|(name, read)| match read {
            Ok(volume) => StorageLink {
                object: volume_object(volume),
                state: StorageReadState::Read,
            },
            Err(state) => StorageLink {
                object: object("v1", "PersistentVolume", None, name, None),
                state: *state,
            },
        });
    let storage_class = match evidence.class {
        ClassEvidence::Named {
            read: Ok(class), ..
        } => Some(StorageLink {
            object: read_class_object(class),
            state: StorageReadState::Read,
        }),
        ClassEvidence::Named {
            name,
            read: Err(state),
        } => Some(StorageLink {
            object: class_object(name, None),
            state: *state,
        }),
        _ => None,
    };
    StorageClaimDiagnosis {
        claim: StorageLink {
            object: claim_object(evidence.claim),
            state: StorageReadState::Read,
        },
        phase: phase.map(str::to_owned),
        binding,
        findings,
        configured: configured(&evidence),
        observed: observed(&evidence),
        unknown: unknown(&evidence),
        volume,
        storage_class,
        consumers_state: evidence.consumers.state,
        consumers: evidence.consumers.items,
        events: evidence.events,
    }
}

/// The diagnosis of a claim a Pod names but that could not be read.
pub(super) fn unread_claim(
    namespace: &str,
    name: &str,
    state: StorageReadState,
    consumers: Consumers,
    events: Vec<StorageEvent>,
    mount_events: StorageReadState,
) -> StorageClaimDiagnosis {
    let ephemeral = consumers.items.iter().any(|pod| pod.ephemeral);
    let mut unknown = Vec::new();
    let mut findings = Vec::new();
    if state == StorageReadState::Missing {
        let detail = if ephemeral {
            "Kubernetes creates this claim for the Pod's ephemeral volume, but it does not exist yet."
        } else {
            "The Pod cannot start until a claim with this name exists in its namespace."
        };
        findings.push(finding(
            StorageSeverity::Error,
            "The claim does not exist",
            detail,
            None,
        ));
    } else {
        unknown.push(row(
            format!("PersistentVolumeClaim {name}"),
            gap(state, "get", "persistentvolumeclaims"),
        ));
    }
    unknown_consumers(&mut unknown, consumers.state);
    unknown_events(&mut unknown, "Mount Events", mount_events);
    StorageClaimDiagnosis {
        claim: StorageLink {
            object: object("v1", "PersistentVolumeClaim", Some(namespace), name, None),
            state,
        },
        phase: None,
        binding: StorageBinding::Unverified,
        findings,
        configured: Vec::new(),
        observed: Vec::new(),
        unknown,
        volume: None,
        storage_class: None,
        consumers_state: consumers.state,
        consumers: consumers.items,
        events,
    }
}
