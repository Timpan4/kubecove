//! Reads the objects around a `PersistentVolumeClaim` and explains its state.
//! A refused or failed read of a related object never fails the diagnosis: it
//! is reported as an unknown fact, never as a missing object.
mod explain;
mod findings;
#[cfg(test)]
mod tests;

use self::explain::{ClassEvidence, Consumers, Evidence, Outcome};
use crate::commands::event_projection::EventProjection;
use crate::commands::events::resource_events_after_fetch_at;
use crate::commands::helpers::{
    fetch_cluster_resource, fetch_resource, list_params, validate_namespace, validate_path_segment,
};
use crate::commands::{BackendCancellationRegistry, ClusterAccess, FiniteRead, diagnostic_field};
use crate::models::{
    AppError, AppErrorKind, StorageClaimDiagnosis, StorageConsumer, StorageDiagnosis, StorageEvent,
    StorageObject, StorageReadState, redact_sensitive_detail,
};
use crate::runtime::State;
use chrono::{SecondsFormat, Utc};
use futures_util::future::{join, join_all, join4};
use k8s_openapi::api::core::v1::{Event, PersistentVolume, PersistentVolumeClaim, Pod};
use k8s_openapi::api::storage::v1::StorageClass;
use kube::{Api, Client};
use kubecove_kube::commands::list_projection;
use serde::Deserialize;

const MAX_CLAIMS: usize = 8;
const POD_PAGE: u32 = 500;
const MAX_POD_PAGES: usize = 10;
const EVENT_PAGE: u32 = 500;
/// Events kept for one object.
const MAX_OBJECT_EVENTS: usize = 10;
const MAX_CONSUMERS: usize = 50;
/// Events of cluster-scoped objects are recorded in this namespace.
const CLUSTER_EVENT_NAMESPACE: &str = "default";
const DEFAULT_CLASS: [&str; 2] = [
    "storageclass.kubernetes.io/is-default-class",
    "storageclass.beta.kubernetes.io/is-default-class",
];
const MOUNT_REASONS: [&str; 7] = [
    "FailedMount",
    "FailedAttachVolume",
    "FailedMapVolume",
    "FailedMountOnFilesystemMismatch",
    "FileSystemResizeFailed",
    "VolumeResizeFailed",
    "VolumeConditionAbnormal",
];

/// The parts of a Pod that say which claims it uses. Everything else in a
/// listed Pod is dropped while decoding.
#[derive(Clone, Deserialize)]
struct PodUse {
    metadata: PodIdentity,
    #[serde(default)]
    spec: PodUseSpec,
    #[serde(default)]
    status: PodUseStatus,
}

#[derive(Clone, Deserialize)]
struct PodIdentity {
    name: String,
    uid: Option<String>,
}

#[derive(Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PodUseSpec {
    node_name: Option<String>,
    volumes: Option<Vec<VolumeUse>>,
}

#[derive(Clone, Default, Deserialize)]
struct PodUseStatus {
    phase: Option<String>,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct VolumeUse {
    name: String,
    persistent_volume_claim: Option<ClaimSource>,
    ephemeral: Option<serde::de::IgnoredAny>,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClaimSource {
    claim_name: String,
}

struct ClaimUse<'a> {
    claim: String,
    volume: &'a str,
    ephemeral: bool,
}

impl PodUse {
    /// Every claim the Pod uses. The claim of a generic ephemeral volume is
    /// named after the Pod and the volume.
    fn claims(&self) -> impl Iterator<Item = ClaimUse<'_>> {
        self.spec.volumes.iter().flatten().filter_map(|volume| {
            let (claim, ephemeral) = match &volume.persistent_volume_claim {
                Some(source) => (source.claim_name.clone(), false),
                None if volume.ephemeral.is_some() => {
                    (format!("{}-{}", self.metadata.name, volume.name), true)
                }
                None => return None,
            };
            Some(ClaimUse {
                claim,
                volume: &volume.name,
                ephemeral,
            })
        })
    }

    fn consumer(&self, namespace: &str, claim: &str) -> Option<StorageConsumer> {
        let uses: Vec<_> = self.claims().filter(|used| used.claim == claim).collect();
        (!uses.is_empty()).then(|| StorageConsumer {
            object: object(
                "v1",
                "Pod",
                Some(namespace),
                &self.metadata.name,
                self.metadata.uid.as_deref(),
            ),
            phase: self.status.phase.clone(),
            node: self.spec.node_name.clone().filter(|node| !node.is_empty()),
            ephemeral: uses.iter().any(|used| used.ephemeral),
            volumes: uses.iter().map(|used| used.volume.to_owned()).collect(),
        })
    }
}

fn object(
    api_version: &str,
    kind: &str,
    namespace: Option<&str>,
    name: &str,
    uid: Option<&str>,
) -> StorageObject {
    StorageObject {
        api_version: api_version.into(),
        kind: kind.into(),
        namespace: namespace.map(str::to_owned),
        name: name.into(),
        uid: uid.map(str::to_owned),
    }
}

fn read_state(error: &AppError) -> StorageReadState {
    match error.kind {
        AppErrorKind::Forbidden => StorageReadState::Denied,
        AppErrorKind::NotFound => StorageReadState::Missing,
        _ => StorageReadState::Failed,
    }
}

fn outcome<T>(result: Result<T, AppError>) -> Outcome<T> {
    result.map_err(|error| read_state(&error))
}

/// Rows of a bounded list, with `Read` only when the list is complete.
struct Listed<T> {
    items: Vec<T>,
    state: StorageReadState,
}

async fn list_pods(client: Client, namespace: &str) -> Listed<PodUse> {
    let api: Api<Pod> = Api::namespaced(client, namespace);
    let mut params = list_params().limit(POD_PAGE);
    let mut items = Vec::new();
    for page_index in 0..MAX_POD_PAGES {
        match list_projection::list::<_, PodUse>(api.clone(), &params).await {
            Ok(mut page) => {
                items.append(&mut page.items);
                match page.metadata.continue_.filter(|token| !token.is_empty()) {
                    Some(token) => params = params.continue_token(&token),
                    None => {
                        return Listed {
                            items,
                            state: StorageReadState::Read,
                        };
                    }
                }
            }
            Err(error) => {
                let state = if page_index == 0 {
                    read_state(&AppError::from(error))
                } else {
                    StorageReadState::Truncated
                };
                return Listed { items, state };
            }
        }
    }
    Listed {
        items,
        state: StorageReadState::Truncated,
    }
}

async fn list_events(client: Client, namespace: &str, selector: &str) -> Listed<Event> {
    let api: Api<Event> = Api::namespaced(client, namespace);
    let params = list_params().fields(selector).limit(EVENT_PAGE);
    match list_projection::list::<_, EventProjection>(api, &params).await {
        Ok(page) => Listed {
            state: if page
                .metadata
                .continue_
                .is_some_and(|token| !token.is_empty())
            {
                StorageReadState::Truncated
            } else {
                StorageReadState::Read
            },
            items: page.items.into_iter().map(|event| event.0).collect(),
        },
        Err(error) => Listed {
            items: Vec::new(),
            state: read_state(&AppError::from(error)),
        },
    }
}

/// Events of exactly `target`, matched by UID when both sides have one.
fn events_of(events: Vec<Event>, target: &StorageObject) -> Vec<StorageEvent> {
    resource_events_after_fetch_at(
        events,
        &target.kind,
        &target.name,
        target.namespace.as_deref(),
        target.uid.as_deref(),
        None,
    )
    .into_iter()
    .take(MAX_OBJECT_EVENTS)
    .map(|mut event| {
        event.message = redact_sensitive_detail(&event.message);
        StorageEvent {
            object: target.clone(),
            event,
        }
    })
    .collect()
}

/// Whether a Pod warning is about its volumes. The scheduler reports volume
/// binding and topology conflicts as `FailedScheduling`.
fn is_storage_warning(event: &Event) -> bool {
    let reason = event.reason.as_deref().unwrap_or_default();
    MOUNT_REASONS.contains(&reason)
        || (reason == "FailedScheduling"
            && event
                .message
                .as_deref()
                .is_some_and(|message| message.to_ascii_lowercase().contains("volume")))
}

/// The class a claim without one would get. Kubernetes picks the newest of
/// several defaults.
async fn default_class(client: Client) -> Outcome<Option<StorageClass>> {
    let api: Api<StorageClass> = Api::all(client);
    let page = outcome(
        api.list(&list_params().limit(EVENT_PAGE))
            .await
            .map_err(AppError::from),
    )?;
    let complete = page.metadata.continue_.is_none_or(|token| token.is_empty());
    let default = page
        .items
        .into_iter()
        .filter(|class| {
            class.metadata.annotations.as_ref().is_some_and(|all| {
                DEFAULT_CLASS
                    .iter()
                    .any(|key| all.get(*key).is_some_and(|value| value == "true"))
            })
        })
        .max_by_key(|class| {
            class
                .metadata
                .creation_timestamp
                .as_ref()
                .map(|time| time.0)
        });
    if default.is_none() && !complete {
        return Err(StorageReadState::Truncated);
    }
    Ok(default)
}

async fn class_evidence(client: Client, claim: &PersistentVolumeClaim) -> ClassEvidence {
    match explain::class_name(claim) {
        Some("") => ClassEvidence::Disabled,
        Some(name) => ClassEvidence::Named {
            name: name.to_owned(),
            read: outcome(fetch_cluster_resource(client, name).await),
        },
        None if explain::phase(claim) == Some("Pending") => {
            ClassEvidence::Unset(Some(default_class(client).await))
        }
        None => ClassEvidence::Unset(None),
    }
}

struct NamespaceUse {
    pods: Listed<PodUse>,
    warnings: Listed<Event>,
}

async fn namespace_use(client: Client, namespace: &str) -> NamespaceUse {
    let (pods, mut warnings) = join(
        list_pods(client.clone(), namespace),
        list_events(client, namespace, "involvedObject.kind=Pod,type=Warning"),
    )
    .await;
    warnings.items.retain(is_storage_warning);
    NamespaceUse { pods, warnings }
}

/// The reads of one claim that do not depend on the namespace's Pods.
struct ClaimReads {
    claim: PersistentVolumeClaim,
    volume: Option<Outcome<PersistentVolume>>,
    class: ClassEvidence,
    claim_events: Listed<Event>,
    volume_events: Option<Listed<Event>>,
}

async fn claim_reads(client: Client, claim: PersistentVolumeClaim, namespace: &str) -> ClaimReads {
    let name = claim.metadata.name.as_deref().unwrap_or_default();
    let volume_name = explain::volume_name(&claim);
    let volume = async {
        Some(outcome(
            fetch_cluster_resource::<PersistentVolume>(client.clone(), volume_name?).await,
        ))
    };
    let volume_events = async {
        let selector = format!(
            "involvedObject.kind=PersistentVolume,involvedObject.name={}",
            volume_name?
        );
        Some(list_events(client.clone(), CLUSTER_EVENT_NAMESPACE, &selector).await)
    };
    let selector = format!("involvedObject.kind=PersistentVolumeClaim,involvedObject.name={name}");
    let (volume, class, claim_events, volume_events) = join4(
        volume,
        class_evidence(client.clone(), &claim),
        list_events(client.clone(), namespace, &selector),
        volume_events,
    )
    .await;
    ClaimReads {
        claim,
        volume,
        class,
        claim_events,
        volume_events,
    }
}

fn consumers_of(
    used: &NamespaceUse,
    subject: Option<&PodUse>,
    namespace: &str,
    claim: &str,
) -> Consumers {
    let mut items: Vec<_> = used
        .pods
        .items
        .iter()
        .filter_map(|pod| pod.consumer(namespace, claim))
        .collect();
    // The opened Pod is known even when the namespace's Pods cannot be listed.
    if let Some(own) = subject.and_then(|pod| pod.consumer(namespace, claim)) {
        items.retain(|consumer| consumer.object.name != own.object.name);
        items.insert(0, own);
    }
    let mut state = used.pods.state;
    if items.len() > MAX_CONSUMERS {
        items.truncate(MAX_CONSUMERS);
        state = StorageReadState::Truncated;
    }
    Consumers { items, state }
}

fn diagnose(
    read: ClaimReads,
    used: &NamespaceUse,
    subject: Option<&PodUse>,
    namespace: &str,
) -> StorageClaimDiagnosis {
    let name = read.claim.metadata.name.clone().unwrap_or_default();
    let consumers = consumers_of(used, subject, namespace, &name);
    let target = explain::claim_object(&read.claim);
    let mut events = events_of(read.claim_events.items, &target);
    if let (Some(listed), Some(Ok(volume))) = (read.volume_events.as_ref(), &read.volume) {
        events.extend(events_of(
            listed.items.clone(),
            &explain::volume_object(volume),
        ));
    }
    for consumer in &consumers.items {
        events.extend(events_of(used.warnings.items.clone(), &consumer.object));
    }
    explain::explain(Evidence {
        claim: &read.claim,
        volume: read.volume.as_ref(),
        class: &read.class,
        consumers,
        events,
        claim_events: read.claim_events.state,
        volume_events: read.volume_events.map(|listed| listed.state),
        mount_events: used.warnings.state,
    })
}

fn replaced(kind: &str, name: &str) -> AppError {
    AppError::new(
        format!("{kind} {name} was replaced after its details loaded"),
        AppErrorKind::NotFound,
    )
}

fn check_uid(
    expected: Option<&str>,
    actual: Option<&str>,
    kind: &str,
    name: &str,
) -> Result<(), AppError> {
    match (expected, actual) {
        (Some(expected), actual) if actual != Some(expected) => Err(replaced(kind, name)),
        _ => Ok(()),
    }
}

async fn storage_diagnosis_from(
    access: &ClusterAccess,
    cluster: String,
    kind: &str,
    name: &str,
    namespace: &str,
    uid: Option<&str>,
) -> Result<StorageDiagnosis, AppError> {
    if cluster.trim().is_empty() || namespace.trim().is_empty() {
        return Err(AppError::new(
            "storage diagnosis requires a context and a namespace",
            AppErrorKind::Validation,
        ));
    }
    validate_namespace(Some(namespace))?;
    validate_path_segment(name, "resource name")?;
    let client = access.read_client(&cluster).await?;
    let (subject, claims, omitted_claims) = match kind {
        "PersistentVolumeClaim" => {
            let claim: PersistentVolumeClaim =
                fetch_resource(client.clone(), Some(namespace), name).await?;
            check_uid(uid, claim.metadata.uid.as_deref(), kind, name)?;
            let subject = explain::claim_object(&claim);
            let (reads, used) = join(
                claim_reads(client.clone(), claim, namespace),
                namespace_use(client, namespace),
            )
            .await;
            (subject, vec![diagnose(reads, &used, None, namespace)], 0)
        }
        "Pod" => pod_claims(client, name, namespace, uid).await?,
        _ => {
            return Err(AppError::new(
                format!("{kind} has no storage diagnosis"),
                AppErrorKind::UnsupportedOperation,
            ));
        }
    };
    Ok(StorageDiagnosis {
        cluster,
        subject,
        read_at: Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
        claims,
        omitted_claims,
    })
}

async fn pod_claims(
    client: Client,
    name: &str,
    namespace: &str,
    uid: Option<&str>,
) -> Result<(StorageObject, Vec<StorageClaimDiagnosis>, usize), AppError> {
    let pod: Pod = fetch_resource(client.clone(), Some(namespace), name).await?;
    check_uid(uid, pod.metadata.uid.as_deref(), "Pod", name)?;
    let subject = object(
        "v1",
        "Pod",
        Some(namespace),
        name,
        pod.metadata.uid.as_deref(),
    );
    let pod: PodUse = serde_json::to_value(&pod)
        .and_then(serde_json::from_value)
        .map_err(|error| {
            AppError::new(error.to_string(), AppErrorKind::Serialization).with_source(error)
        })?;
    let mut names = Vec::new();
    for used in pod.claims() {
        if !names.contains(&used.claim) {
            names.push(used.claim);
        }
    }
    if names.is_empty() {
        return Ok((subject, Vec::new(), 0));
    }
    let omitted = names.len().saturating_sub(MAX_CLAIMS);
    names.truncate(MAX_CLAIMS);
    let reads = join_all(names.into_iter().map(|claim_name| {
        let client = client.clone();
        async move {
            match fetch_resource::<PersistentVolumeClaim>(
                client.clone(),
                Some(namespace),
                &claim_name,
            )
            .await
            {
                Ok(claim) => Ok(claim_reads(client, claim, namespace).await),
                Err(error) => Err((claim_name, read_state(&error))),
            }
        }
    }));
    let (reads, used) = join(reads, namespace_use(client, namespace)).await;
    let claims = reads
        .into_iter()
        .map(|read| match read {
            Ok(read) => diagnose(read, &used, Some(&pod), namespace),
            Err((claim, state)) => {
                let consumers = consumers_of(&used, Some(&pod), namespace, &claim);
                let events = consumers
                    .items
                    .iter()
                    .flat_map(|consumer| events_of(used.warnings.items.clone(), &consumer.object))
                    .collect();
                explain::unread_claim(
                    namespace,
                    &claim,
                    state,
                    consumers,
                    events,
                    used.warnings.state,
                )
            }
        })
        .collect();
    Ok((subject, claims, omitted))
}

pub async fn get_storage_diagnosis(
    cluster_context: String,
    kind: String,
    name: String,
    namespace: String,
    uid: Option<String>,
    kubeconfig_env_var: Option<String>,
    request_id: Option<String>,
    cancel_scope: Option<String>,
    cancellations: State<'_, BackendCancellationRegistry>,
) -> Result<StorageDiagnosis, AppError> {
    FiniteRead::new("get_storage_diagnosis")
        .label("context", &cluster_context)
        .label("kind", &kind)
        .label("namespace", &namespace)
        .label("name", &name)
        .cancellable(&cancellations, cancel_scope, request_id)
        .run(
            Box::pin(async move {
                let access = ClusterAccess::resolve(kubeconfig_env_var.as_deref())?;
                Box::pin(storage_diagnosis_from(
                    &access,
                    cluster_context,
                    &kind,
                    &name,
                    &namespace,
                    uid.as_deref(),
                ))
                .await
            }),
            |diagnosis| vec![diagnostic_field("claims", diagnosis.claims.len())],
        )
        .await
}
