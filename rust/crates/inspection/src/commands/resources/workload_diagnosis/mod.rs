//! Read-only diagnosis of a Pending Pod, a controller without its Pods, a failed Job and the last
//! runs of a `CronJob`.
//!
//! `scheduling` reports the Pod and what the scheduler said, `requests` counts requests as the
//! scheduler does, `capacity` compares them with node allocatable, `creation` explains refused
//! Pods, and `jobs` covers batch. A denied or partial read becomes a gap, never an empty answer.
pub(crate) mod autoscalers;
pub(crate) mod capacity;
pub(crate) mod creation;
mod jobs;
pub(crate) mod requests;
mod scheduler_message;
pub(crate) mod scheduling;

#[cfg(test)]
mod tests;

use crate::commands::events::{event_count, event_source, event_timestamp};
use crate::commands::helpers::{
    extract_owner_ref_summary, k8s_timestamp_to_datetime, validate_namespace, validate_path_segment,
};
use crate::commands::{
    BackendCancellationRegistry, ClusterAccess, FiniteRead,
    builtin_kinds::{BuiltinKind, builtin_kind},
    diagnostic_field,
};
use crate::models::{
    AppError, AppErrorKind, DeliveryGap, DeliveryGapReason, DeliveryObjectRef, ReportedCondition,
    ReportedEvent, WorkloadDiagnosis, redact_sensitive_detail,
};
use crate::runtime::State;
use chrono::{SecondsFormat, Utc};
use k8s_openapi::api::apps::v1::{DaemonSet, Deployment, ReplicaSet, StatefulSet};
use k8s_openapi::api::batch::v1::{CronJob, Job};
use k8s_openapi::api::core::v1::{Event, Pod};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::Time;
use k8s_openapi::{Metadata, NamespaceResourceScope};
use kube::Client;
use kube::api::{Api, ListParams, ObjectMeta};
use kubecove_kube::commands::list_projection;
use serde::de::DeserializeOwned;

const PAGE: u32 = 500;
/// Events about one object. Kubernetes folds repeats, so more than this is unusual.
const MAX_EVENTS: usize = 100;
const SHOWN_EVENTS: usize = 3;
/// Owner references followed, such as Pod to `ReplicaSet` to Deployment.
const MAX_OWNERS: usize = 3;

pub async fn get_workload_diagnosis(
    cluster_context: String,
    kind: String,
    name: String,
    namespace: String,
    uid: Option<String>,
    kubeconfig_env_var: Option<String>,
    request_id: Option<String>,
    cancel_scope: Option<String>,
    cancellations: State<'_, BackendCancellationRegistry>,
) -> Result<WorkloadDiagnosis, AppError> {
    if cluster_context.trim().is_empty() {
        return Err(AppError::new(
            "a workload diagnosis requires an exact context",
            AppErrorKind::Validation,
        ));
    }
    validate_namespace(Some(&namespace))?;
    validate_path_segment(&name, "resource name")?;
    FiniteRead::new("get_workload_diagnosis")
        .label("context", &cluster_context)
        .label("kind", &kind)
        .label("namespace", &namespace)
        .label("name", &name)
        .cancellable(&cancellations, cancel_scope, request_id)
        .run(
            Box::pin(async move {
                let client = ClusterAccess::resolve(kubeconfig_env_var.as_deref())?
                    .read_client(&cluster_context)
                    .await?;
                let mut reads = Reads {
                    client,
                    cluster: cluster_context,
                    namespace,
                    gaps: Vec::new(),
                };
                Box::pin(diagnose(&mut reads, &kind, &name, uid.as_deref())).await
            }),
            |diagnosis| {
                vec![
                    diagnostic_field("kind", &diagnosis.object.kind),
                    diagnostic_field("gaps", diagnosis.gaps.len()),
                ]
            },
        )
        .await
}

async fn diagnose(
    reads: &mut Reads,
    kind: &str,
    name: &str,
    uid: Option<&str>,
) -> Result<WorkloadDiagnosis, AppError> {
    let mut diagnosis = WorkloadDiagnosis {
        cluster: reads.cluster.clone(),
        read_at: Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
        object: reads.reference(kind, name, None),
        owners: Vec::new(),
        scheduling: None,
        creation: None,
        autoscalers: None,
        job: None,
        cron_job: None,
        gaps: Vec::new(),
    };
    match kind {
        "Pod" => {
            let pod: Pod = reads.target(kind, name, uid).await?;
            diagnosis.object.uid.clone_from(&pod.metadata.uid);
            let phase = pod
                .status
                .as_ref()
                .and_then(|status| status.phase.as_deref());
            if phase == Some("Pending") && pod.metadata.deletion_timestamp.is_none() {
                diagnosis.owners = owners(reads, &pod.metadata).await?;
                diagnosis.scheduling = Some(scheduling::read(reads, &pod).await?);
            }
        }
        "ReplicaSet" => {
            let set: ReplicaSet = reads.target(kind, name, uid).await?;
            diagnosis.object.uid.clone_from(&set.metadata.uid);
            diagnosis.creation = creation::replica_set(reads, &set).await?;
            if diagnosis.creation.is_some() {
                diagnosis.owners = owners(reads, &set.metadata).await?;
            }
        }
        "Deployment" => {
            let deployment: Deployment = reads.target(kind, name, uid).await?;
            diagnosis.object.uid.clone_from(&deployment.metadata.uid);
            diagnosis.creation = creation::deployment(reads, &deployment).await?;
        }
        "StatefulSet" => {
            let set: StatefulSet = reads.target(kind, name, uid).await?;
            diagnosis.object.uid.clone_from(&set.metadata.uid);
            diagnosis.creation = creation::stateful_set(reads, &set).await?;
        }
        "DaemonSet" => {
            let set: DaemonSet = reads.target(kind, name, uid).await?;
            diagnosis.object.uid.clone_from(&set.metadata.uid);
            diagnosis.creation = creation::daemon_set(reads, &set).await?;
        }
        "Job" => {
            let job: Job = reads.target(kind, name, uid).await?;
            diagnosis.object.uid.clone_from(&job.metadata.uid);
            diagnosis.owners = owners(reads, &job.metadata).await?;
            diagnosis.creation = creation::job(reads, &job).await?;
            diagnosis.job = Some(jobs::outcome(reads, &job).await?);
        }
        "CronJob" => {
            let cron: CronJob = reads.target(kind, name, uid).await?;
            diagnosis.object.uid.clone_from(&cron.metadata.uid);
            diagnosis.cron_job = Some(jobs::runs(reads, &cron).await?);
        }
        _ => {
            return Err(AppError::new(
                format!("{kind} has no workload diagnosis"),
                AppErrorKind::UnsupportedOperation,
            ));
        }
    }
    if diagnosis.scheduling.is_some() || diagnosis.creation.is_some() {
        let workload = diagnosis.owners.last().unwrap_or(&diagnosis.object).clone();
        diagnosis.autoscalers = autoscalers::targeting(reads, &workload).await?;
    }
    diagnosis.gaps = std::mem::take(&mut reads.gaps);
    Ok(diagnosis)
}

/// The scope of one diagnosis and the gaps its reads left.
pub(crate) struct Reads {
    pub(crate) client: Client,
    pub(crate) cluster: String,
    pub(crate) namespace: String,
    pub(crate) gaps: Vec<DeliveryGap>,
}

/// Rows of a bounded list. `complete` is false when more exist than were read.
pub(crate) struct Listed<T> {
    pub(crate) items: Vec<T>,
    pub(crate) complete: bool,
}

impl Reads {
    pub(crate) fn reference(&self, kind: &str, name: &str, uid: Option<&str>) -> DeliveryObjectRef {
        let builtin = builtin_kind(kind);
        DeliveryObjectRef {
            cluster: self.cluster.clone(),
            api_version: builtin.map(BuiltinKind::api_version),
            kind: kind.to_string(),
            namespace: builtin
                .is_none_or(|entry| entry.namespaced)
                .then(|| self.namespace.clone()),
            name: name.to_string(),
            uid: uid.map(str::to_string),
        }
    }

    pub(crate) fn api<K>(&self) -> Api<K>
    where
        K: k8s_openapi::Resource<Scope = NamespaceResourceScope> + Metadata<Ty = ObjectMeta>,
        K: Clone + DeserializeOwned + std::fmt::Debug,
    {
        Api::namespaced(self.client.clone(), &self.namespace)
    }

    /// The diagnosed object. Its failure is the command's failure, and another UID under the
    /// same name is never diagnosed as if it were the object the user opened.
    pub(crate) async fn target<K>(
        &self,
        kind: &str,
        name: &str,
        uid: Option<&str>,
    ) -> Result<K, AppError>
    where
        K: k8s_openapi::Resource<Scope = NamespaceResourceScope> + Metadata<Ty = ObjectMeta>,
        K: Clone + DeserializeOwned + std::fmt::Debug,
    {
        let object = self.api::<K>().get(name).await.map_err(AppError::from)?;
        if uid.is_some() && object.metadata().uid.as_deref() != uid {
            return Err(AppError::new(
                format!("{kind} {name} was replaced. The name now belongs to another object."),
                AppErrorKind::NotFound,
            ));
        }
        Ok(object)
    }

    /// Records why a supporting read failed. Cancellation and an expired sign-in are not gaps in
    /// the evidence, so they stay errors.
    pub(crate) fn failed(
        &mut self,
        error: impl Into<AppError>,
        what: &str,
        object: Option<DeliveryObjectRef>,
    ) -> Result<(), AppError> {
        let error = error.into();
        let (reason, state) = match error.kind {
            AppErrorKind::Cancelled | AppErrorKind::CredentialUnavailable => return Err(error),
            AppErrorKind::Forbidden => (DeliveryGapReason::Denied, "you have no permission"),
            AppErrorKind::NotFound => (DeliveryGapReason::Missing, "no longer exists"),
            _ => (DeliveryGapReason::Unavailable, "the read failed"),
        };
        self.gap(reason, format!("{what}: {state}."), object);
        Ok(())
    }

    pub(crate) fn gap(
        &mut self,
        reason: DeliveryGapReason,
        message: String,
        object: Option<DeliveryObjectRef>,
    ) {
        self.gaps.push(DeliveryGap {
            reason,
            message,
            object,
        });
    }

    /// Up to `max` rows in pages. `None` after recording a gap that names `what`.
    pub(crate) async fn list<K, P>(
        &mut self,
        api: Api<K>,
        params: ListParams,
        max: usize,
        what: &str,
    ) -> Result<Option<Listed<P>>, AppError>
    where
        K: kube::Resource + Clone,
        P: DeserializeOwned + Clone + Send,
    {
        let mut params = params.limit(PAGE.min(max as u32));
        let mut items = Vec::new();
        loop {
            let page = match list_projection::list::<K, P>(api.clone(), &params).await {
                Ok(page) => page,
                Err(error) => {
                    self.failed(error, what, None)?;
                    return Ok(None);
                }
            };
            items.extend(page.items);
            let next = page.metadata.continue_.filter(|token| !token.is_empty());
            let complete = next.is_none() && items.len() <= max;
            if complete || items.len() >= max {
                items.truncate(max);
                return Ok(Some(Listed { items, complete }));
            }
            params.continue_token = next;
        }
    }

    /// Events with `reason` about exactly `object`, newest first.
    pub(crate) async fn events(
        &mut self,
        object: &DeliveryObjectRef,
        reason: &str,
    ) -> Result<Vec<ReportedEvent>, AppError> {
        let Some(uid) = object.uid.as_deref() else {
            return Ok(Vec::new());
        };
        let fields = format!("involvedObject.uid={uid},reason={reason}");
        let what = format!("{reason} Events of {} {}", object.kind, object.name);
        let api = self.api::<Event>();
        let params = ListParams::default().fields(&fields);
        let Some(list) = self
            .list::<_, Event>(api, params, MAX_EVENTS, &what)
            .await?
        else {
            return Ok(Vec::new());
        };
        if !list.complete {
            self.gap(
                DeliveryGapReason::Truncated,
                format!("{what}: only the first {MAX_EVENTS} were read."),
                None,
            );
        }
        let mut events: Vec<_> = list
            .items
            .into_iter()
            .filter(|event| {
                event.involved_object.uid.as_deref() == Some(uid)
                    && event.reason.as_deref() == Some(reason)
            })
            .map(|event| (event_timestamp(&event), event))
            .collect();
        events.sort_by_key(|(seen, _)| std::cmp::Reverse(*seen));
        events.truncate(SHOWN_EVENTS);
        Ok(events
            .into_iter()
            .map(|(seen, event)| ReportedEvent {
                source: event_source(&event),
                count: event_count(&event),
                name: event.metadata.name.unwrap_or_default(),
                reason: event.reason.unwrap_or_default(),
                message: redact_sensitive_detail(&event.message.unwrap_or_default()),
                last_seen_at: seen.map(|seen| seen.to_rfc3339()),
            })
            .collect())
    }
}

fn time(value: Option<&Time>) -> Option<String> {
    value
        .and_then(|time| k8s_timestamp_to_datetime(&time.0))
        .map(|time| time.to_rfc3339())
}

pub(crate) fn condition(
    condition_type: &str,
    status: &str,
    reason: Option<&String>,
    message: Option<&String>,
    transition: Option<&Time>,
) -> ReportedCondition {
    let text = |value: Option<&String>| value.filter(|text| !text.is_empty()).cloned();
    ReportedCondition {
        condition_type: condition_type.to_string(),
        status: status.to_string(),
        reason: text(reason),
        message: text(message).map(|message| redact_sensitive_detail(&message)),
        last_transition_at: time(transition),
    }
}

/// Whether `metadata` names `uid` as its controller.
fn controlled_by(metadata: &ObjectMeta, uid: &str) -> bool {
    extract_owner_ref_summary(metadata).is_some_and(|owner| owner.uid == uid)
}

/// Follows controller references by UID. An owner that cannot be read ends the chain with a gap,
/// because the workload above it is then unknown.
pub(crate) async fn owners(
    reads: &mut Reads,
    metadata: &ObjectMeta,
) -> Result<Vec<DeliveryObjectRef>, AppError> {
    let mut chain = Vec::new();
    let mut next = extract_owner_ref_summary(metadata);
    while let Some(owner) = next.take() {
        let mut reference = reads.reference(&owner.kind, &owner.name, Some(&owner.uid));
        reference.api_version = Some(owner.api_version.clone());
        chain.push(reference.clone());
        if chain.len() == MAX_OWNERS {
            break;
        }
        // Only these built-in kinds have a controller of their own.
        let read = match (owner.api_version.as_str(), owner.kind.as_str()) {
            ("apps/v1", "ReplicaSet") => {
                let api = reads.api::<ReplicaSet>();
                let read = api.get_metadata(&owner.name).await;
                read.map(|object| object.metadata)
            }
            ("batch/v1", "Job") => {
                let api = reads.api::<Job>();
                let read = api.get_metadata(&owner.name).await;
                read.map(|object| object.metadata)
            }
            _ => break,
        };
        let what = format!("Owner {} {}", owner.kind, owner.name);
        match read {
            Ok(metadata) if metadata.uid.as_deref() == Some(owner.uid.as_str()) => {
                next = extract_owner_ref_summary(&metadata);
            }
            Ok(_) => reads.gap(
                DeliveryGapReason::Missing,
                format!("{what}: replaced by another object with the same name."),
                Some(reference),
            ),
            Err(error) => reads.failed(error, &what, Some(reference))?,
        }
    }
    Ok(chain)
}
