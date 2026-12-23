//! One read that explains a stuck Deployment rollout. It follows controller
//! owner UIDs from the Deployment to its new `ReplicaSet` and that set's Pods, so
//! a recreated Pod or a same-named Deployment never mixes in. A denied read
//! becomes a gap and the rest is kept.

mod assess;
mod objects;
mod observed;
mod pods;
#[cfg(test)]
mod tests;

use self::assess::{Findings, build};
use self::objects::{Scope, controller, live_uid, object_ref, revision_number};
use self::pods::{
    ReadinessDeadline, apply_registry_events, failures_of, is_active, is_ready, not_ready_failures,
    owned_by,
};
use crate::commands::helpers::{list_params, validate_namespace, validate_path_segment};
use crate::commands::{BackendCancellationRegistry, ClusterAccess, FiniteRead, diagnostic_field};
use crate::models::{
    AppError, AppErrorKind, RolloutDiagnosis, RolloutEvent, RolloutEvidence, RolloutEvidenceSource,
    RolloutGap, RolloutGapStatus, RolloutObjectRef, redact_sensitive_detail,
};
use crate::runtime::State;
use k8s_openapi::api::apps::v1::{Deployment, ReplicaSet};
use k8s_openapi::api::core::v1::{Event, Pod};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::LabelSelector;
use kube::api::{Api, ListParams};
use kube::core::Selector;
use kubecove_kube::commands::list_projection::{bounded_join_all, list};
use std::cmp::Reverse;

/// `ReplicaSets` and Pods read for one rollout. More than this is reported as cut.
const MAX_OBJECTS: u32 = 200;
/// Failing Pods whose Events are read.
const MAX_EVENT_PODS: usize = 3;
const MAX_EVENTS: usize = 10;
const MAX_EVENT_READS: usize = 5;

pub async fn get_rollout_diagnosis(
    cluster_context: String,
    kind: String,
    name: String,
    namespace: String,
    uid: Option<String>,
    kubeconfig_env_var: Option<String>,
    request_id: Option<String>,
    cancel_scope: Option<String>,
    cancellations: State<'_, BackendCancellationRegistry>,
) -> Result<RolloutDiagnosis, AppError> {
    FiniteRead::new("get_rollout_diagnosis")
        .label("context", &cluster_context)
        .label("kind", &kind)
        .label("namespace", &namespace)
        .label("name", &name)
        .cancellable(&cancellations, cancel_scope, request_id)
        .run(
            Box::pin(async move {
                let access = ClusterAccess::resolve(kubeconfig_env_var.as_deref())?;
                rollout_diagnosis_from(&access, cluster_context, kind, name, namespace, uid).await
            }),
            |diagnosis| {
                vec![
                    diagnostic_field("failures", diagnosis.failures.len()),
                    diagnostic_field("gaps", diagnosis.gaps.len()),
                ]
            },
        )
        .await
}

pub async fn rollout_diagnosis_from(
    access: &ClusterAccess,
    cluster_context: String,
    kind: String,
    name: String,
    namespace: String,
    uid: Option<String>,
) -> Result<RolloutDiagnosis, AppError> {
    validate_namespace(Some(&namespace))?;
    validate_path_segment(&name, "resource name")?;
    if !matches!(kind.as_str(), "Deployment" | "Pod") {
        return Err(AppError::new(
            format!("Rollouts are explained for Deployments and Pods, not {kind}"),
            AppErrorKind::Validation,
        ));
    }
    let client = access.read_client(&cluster_context).await?;
    let reader = Reader {
        client,
        scope: Scope {
            cluster: cluster_context,
            namespace,
        },
    };
    if kind == "Deployment" {
        let deployment: Deployment = reader.api().get(&name).await.map_err(AppError::from)?;
        require_uid("Deployment", &name, uid.as_deref(), &deployment)?;
        Box::pin(reader.explain(deployment, None)).await
    } else {
        let pod: Pod = reader.api().get(&name).await.map_err(AppError::from)?;
        require_uid("Pod", &name, uid.as_deref(), &pod)?;
        Box::pin(reader.explain_pod(pod)).await
    }
}

/// A recreated object has the same name and another UID. Its rollout is not
/// the one the caller asked about.
fn require_uid<K: kube::Resource>(
    kind: &str,
    name: &str,
    expected: Option<&str>,
    object: &K,
) -> Result<(), AppError> {
    let live = live_uid(object.meta()).ok_or_else(|| {
        AppError::new(
            format!("{kind} is missing its Kubernetes UID"),
            AppErrorKind::Cluster,
        )
    })?;
    if expected.is_some_and(|expected| !expected.is_empty() && expected != live) {
        return Err(AppError::new(
            format!("{kind} {name} was replaced since this view was opened"),
            AppErrorKind::NotFound,
        ));
    }
    Ok(())
}

struct Reader {
    client: kube::Client,
    scope: Scope,
}

/// The Pod the read started from and the `ReplicaSet` that owns it.
struct Origin {
    pod: Pod,
    set: ReplicaSet,
}

impl Reader {
    fn api<K>(&self) -> Api<K>
    where
        K: kube::Resource<Scope = kube::core::NamespaceResourceScope>,
        K::DynamicType: Default,
    {
        Api::namespaced(self.client.clone(), &self.scope.namespace)
    }

    async fn explain_pod(&self, pod: Pod) -> Result<RolloutDiagnosis, AppError> {
        let seen = |pod: &Pod| RolloutDiagnosis {
            observed: vec![observed::pod(&self.scope, pod)],
            ..assess::not_applicable(&self.scope, "Pod")
        };
        let Some(set_ref) = controller(&self.scope, &pod.metadata, "ReplicaSet") else {
            return Ok(seen(&pod));
        };
        let set = match self.owner::<ReplicaSet>(&set_ref).await {
            Ok(set) => set,
            Err(gap) => return Ok(self.pod_only(pod, set_ref, None, None, gap).await),
        };
        let Some(deployment_ref) = controller(&self.scope, &set.metadata, "Deployment") else {
            return Ok(seen(&pod));
        };
        match self.owner::<Deployment>(&deployment_ref).await {
            Ok(deployment) => Box::pin(self.explain(deployment, Some(Origin { pod, set }))).await,
            Err(gap) => Ok(self
                .pod_only(pod, set_ref, Some(&set), Some(deployment_ref), gap)
                .await),
        }
    }

    /// Reads an owner by name and accepts it only with the referenced UID.
    async fn owner<K>(&self, owner: &RolloutObjectRef) -> Result<K, RolloutGap>
    where
        K: kube::Resource<Scope = kube::core::NamespaceResourceScope>
            + Clone
            + std::fmt::Debug
            + serde::de::DeserializeOwned,
        K::DynamicType: Default,
    {
        let missing = || RolloutGap {
            kind: owner.kind.clone(),
            status: RolloutGapStatus::Missing,
            message: format!(
                "{} {} was deleted or replaced, so its owner chain ends here.",
                owner.kind, owner.name
            ),
        };
        match self.api::<K>().get(&owner.name).await {
            Ok(object) if live_uid(object.meta()) == Some(owner.uid.as_str()) => Ok(object),
            Ok(_) => Err(missing()),
            Err(kube::Error::Api(status)) if status.code == 404 => Err(missing()),
            Err(error) => Err(self.read_gap(&owner.kind, "read", error)),
        }
    }

    /// The Pod's own evidence, when its rollout cannot be reached. `read_set`
    /// is its `ReplicaSet` when that one could be read.
    async fn pod_only(
        &self,
        pod: Pod,
        set: RolloutObjectRef,
        read_set: Option<&ReplicaSet>,
        deployment: Option<RolloutObjectRef>,
        gap: RolloutGap,
    ) -> RolloutDiagnosis {
        let mut gaps = vec![gap];
        let mut failures = failures_of(&self.scope, std::slice::from_ref(&pod));
        if failures.is_empty() {
            // Without the Deployment, only a long wait separates this from a start.
            failures = not_ready_failures(
                &self.scope,
                std::slice::from_ref(&pod),
                ReadinessDeadline::DEFAULT,
            );
        }
        let events = self
            .events(vec![object_ref(&self.scope, &pod)], &mut gaps)
            .await;
        apply_registry_events(&mut failures, &events);
        let mut diagnosis = build(
            &self.scope,
            Findings {
                deployment: None,
                deployment_ref: deployment,
                new_set: None,
                held_back: false,
                owner_set: Some(set),
                last_available: None,
                waiting_pods: waiting(&self.scope, std::slice::from_ref(&pod)),
                failures,
                events,
                gaps,
            },
        );
        diagnosis.observed = read_set
            .map(|set| observed::replica_set(&self.scope, set))
            .into_iter()
            .chain([observed::pod(&self.scope, &pod)])
            .collect();
        diagnosis
    }

    async fn explain(
        &self,
        deployment: Deployment,
        origin: Option<Origin>,
    ) -> Result<RolloutDiagnosis, AppError> {
        // A finished rollout is current evidence on its own. Older Events and
        // Pods must not bring a cleared failure back, so they are not read.
        if assess::is_complete(&deployment) {
            let mut healthy = assess::healthy(&self.scope, &deployment);
            healthy.observed = vec![observed::deployment(&self.scope, &deployment)];
            if let Some(Origin { pod, set }) = &origin {
                healthy
                    .observed
                    .push(observed::replica_set(&self.scope, set));
                healthy.observed.push(observed::pod(&self.scope, pod));
            }
            return Ok(healthy);
        }
        let mut gaps = Vec::new();
        let deployment_ref = object_ref(&self.scope, &deployment);
        // The new revision's Pods can leave the opened one out. It was read all the same.
        let opened = origin.as_ref().map(|origin| origin.pod.clone());
        let mut observed = vec![observed::deployment(&self.scope, &deployment)];
        let (origin_pod, origin_set) = origin.map_or((None, None), |o| (Some(o.pod), Some(o.set)));

        let sets = self
            .owned::<ReplicaSet>(
                "ReplicaSet",
                &deployment.spec.selector,
                &deployment_ref.uid,
                origin_set,
                &mut gaps,
            )
            .await;
        let named = Self::new_set(&deployment, &sets, &mut gaps);
        let held_back = named.is_some_and(|index| assess::is_held_back(&deployment, &sets[index]));
        if held_back {
            gaps.push(RolloutGap {
                kind: "ReplicaSet".to_owned(),
                status: RolloutGapStatus::Missing,
                message: "The Deployment is paused, so its latest change has no ReplicaSet yet."
                    .to_owned(),
            });
        }
        let new_index = named.filter(|_| !held_back);
        let last_available = sets
            .iter()
            .enumerate()
            .filter(|(index, set)| {
                Some(*index) != new_index
                    && set
                        .status
                        .as_ref()
                        .and_then(|status| status.available_replicas)
                        .unwrap_or(0)
                        > 0
            })
            .max_by_key(|(_, set)| revision_number(&set.metadata))
            .map(|(_, set)| set.clone());
        let new_set = new_index.map(|index| sets[index].clone());

        let pods = match &new_set {
            Some(set) => {
                let uid = live_uid(&set.metadata).unwrap_or_default().to_owned();
                self.owned::<Pod>("Pod", &set.spec.selector, &uid, origin_pod, &mut gaps)
                    .await
            }
            None => Vec::new(),
        };
        observed.extend(
            new_set
                .as_ref()
                .map(|set| observed::replica_set(&self.scope, set)),
        );
        let (seen, unobserved_pods) = observed::pods(&self.scope, &pods, opened.as_ref());
        observed.extend(seen);
        let mut failures = failures_of(&self.scope, &pods);
        failures.extend(not_ready_failures(
            &self.scope,
            &pods,
            assess::readiness_deadline(&deployment),
        ));
        let waiting_pods = waiting(&self.scope, &pods);

        let mut involved = vec![deployment_ref.clone()];
        involved.extend(new_set.as_ref().map(|set| object_ref(&self.scope, set)));
        let failing = failures.iter().flat_map(|failure| &failure.pods);
        let mut event_pods: Vec<RolloutObjectRef> = Vec::new();
        for pod in failing.chain(&waiting_pods) {
            if event_pods.len() < MAX_EVENT_PODS && !event_pods.contains(pod) {
                event_pods.push(pod.clone());
            }
        }
        involved.extend(event_pods);
        let events = self.events(involved, &mut gaps).await;
        apply_registry_events(&mut failures, &events);

        let mut diagnosis = build(
            &self.scope,
            Findings {
                deployment: Some(deployment),
                deployment_ref: Some(deployment_ref),
                new_set,
                held_back,
                owner_set: None,
                last_available,
                waiting_pods,
                failures,
                events,
                gaps,
            },
        );
        diagnosis.observed = observed;
        diagnosis.unobserved_pods = unobserved_pods;
        Ok(diagnosis)
    }

    /// The set whose revision the Deployment names. Without an annotation the
    /// highest revision is the new one.
    fn new_set(
        deployment: &Deployment,
        sets: &[ReplicaSet],
        gaps: &mut Vec<RolloutGap>,
    ) -> Option<usize> {
        let mut missing = |message: String| {
            // A denied list already says why the set is unknown.
            if !gaps.iter().any(|gap| gap.kind == "ReplicaSet") {
                gaps.push(RolloutGap {
                    kind: "ReplicaSet".to_owned(),
                    status: RolloutGapStatus::Missing,
                    message,
                });
            }
        };
        if !assess::is_observed(deployment) {
            // The annotation still names the previous revision.
            missing(
                "Kubernetes has not processed the latest Deployment change, so the new ReplicaSet is not known yet."
                    .to_owned(),
            );
            return None;
        }
        let Some(revision) = revision_number(&deployment.metadata) else {
            let newest = (0..sets.len())
                .filter(|index| revision_number(&sets[*index].metadata).is_some())
                .max_by_key(|index| revision_number(&sets[*index].metadata));
            if newest.is_none() {
                missing("This Deployment has no ReplicaSet with a revision yet.".to_owned());
            }
            return newest;
        };
        let found = sets
            .iter()
            .position(|set| revision_number(&set.metadata) == Some(revision));
        if found.is_none() {
            missing(format!(
                "No ReplicaSet of this Deployment has revision {revision}."
            ));
        }
        found
    }

    /// Objects under `selector` whose controller has exactly `owner_uid`.
    /// `known` was read by name earlier and stands in when the list is denied.
    async fn owned<K>(
        &self,
        kind: &str,
        selector: &LabelSelector,
        owner_uid: &str,
        known: Option<K>,
        gaps: &mut Vec<RolloutGap>,
    ) -> Vec<K>
    where
        K: kube::Resource<Scope = kube::core::NamespaceResourceScope>
            + Clone
            + std::fmt::Debug
            + serde::de::DeserializeOwned,
        K::DynamicType: Default,
    {
        let mut items = match Selector::try_from(selector.clone()) {
            Ok(selector) if !selector.selects_all() => {
                let params = ListParams::default()
                    .labels(&selector.to_string())
                    .limit(MAX_OBJECTS);
                match self.api::<K>().list(&params).await {
                    Ok(page) => {
                        if page
                            .metadata
                            .continue_
                            .is_some_and(|token| !token.is_empty())
                        {
                            gaps.push(RolloutGap {
                                kind: kind.to_owned(),
                                status: RolloutGapStatus::Truncated,
                                message: format!(
                                    "Only the first {MAX_OBJECTS} matching {kind}s were read."
                                ),
                            });
                        }
                        page.items
                    }
                    Err(error) => {
                        gaps.push(self.read_gap(kind, "list", error));
                        Vec::new()
                    }
                }
            }
            _ => {
                gaps.push(RolloutGap {
                    kind: kind.to_owned(),
                    status: RolloutGapStatus::Failed,
                    message: format!("The selector for {kind}s is not usable."),
                });
                Vec::new()
            }
        };
        if let Some(known) = known
            && !items
                .iter()
                .any(|item| live_uid(item.meta()) == live_uid(known.meta()))
        {
            items.push(known);
        }
        items.retain(|item| owned_by(item.meta(), owner_uid));
        items
    }

    /// Warning Events of these exact objects, newest first.
    async fn events(
        &self,
        objects: Vec<RolloutObjectRef>,
        gaps: &mut Vec<RolloutGap>,
    ) -> Vec<RolloutEvent> {
        let reads = objects.into_iter().map(|object| async move {
            let params = list_params().fields(&format!("involvedObject.uid={}", object.uid));
            let result = list::<Event, super::event_projection::EventProjection>(
                self.api::<Event>(),
                &params,
            )
            .await;
            (object, result)
        });
        let mut events = Vec::new();
        for (object, result) in bounded_join_all(reads, MAX_EVENT_READS).await {
            match result {
                Ok(items) => events.extend(
                    items
                        .into_iter()
                        .filter_map(|event| warning_event(&object, event.0)),
                ),
                Err(error) => {
                    let gap = self.read_gap("Event", "list", error);
                    if !gaps.contains(&gap) {
                        gaps.push(gap);
                    }
                }
            }
        }
        events.sort_by_key(|event| Reverse(event.0));
        if events.len() > MAX_EVENTS {
            gaps.push(RolloutGap {
                kind: "Event".to_owned(),
                status: RolloutGapStatus::Truncated,
                message: format!("Only the newest {MAX_EVENTS} warning Events are shown."),
            });
        }
        events
            .into_iter()
            .take(MAX_EVENTS)
            .map(|(_, event)| event)
            .collect()
    }

    fn read_gap(&self, kind: &str, verb: &str, error: kube::Error) -> RolloutGap {
        let error = AppError::from(error);
        let namespace = &self.scope.namespace;
        if error.kind == AppErrorKind::Forbidden {
            return RolloutGap {
                kind: kind.to_owned(),
                status: RolloutGapStatus::Denied,
                message: format!("Permission denied to {verb} {kind}s in {namespace}."),
            };
        }
        RolloutGap {
            kind: kind.to_owned(),
            status: RolloutGapStatus::Failed,
            message: format!(
                "Could not {verb} {kind}s in {namespace}: {}",
                redact_sensitive_detail(&error.message)
            ),
        }
    }
}

/// Active Pods that are not ready, whether or not a container reports why.
fn waiting(scope: &Scope, pods: &[Pod]) -> Vec<RolloutObjectRef> {
    pods.iter()
        .filter(|pod| is_active(pod) && !is_ready(pod))
        .map(|pod| object_ref(scope, pod))
        .collect()
}

fn warning_event(
    object: &RolloutObjectRef,
    event: Event,
) -> Option<(Option<chrono::DateTime<chrono::Utc>>, RolloutEvent)> {
    if event.type_.as_deref() != Some("Warning")
        || event.involved_object.uid.as_deref() != Some(object.uid.as_str())
    {
        return None;
    }
    let seen = super::events::event_timestamp(&event);
    let count = super::events::event_count(&event);
    let name = event.metadata.name.unwrap_or_default();
    Some((
        seen,
        RolloutEvent {
            event_type: "Warning".to_owned(),
            reason: event.reason.unwrap_or_else(|| "Event".to_owned()),
            message: redact_sensitive_detail(&event.message.unwrap_or_default()),
            count,
            last_seen_at: seen.map(|seen| seen.to_rfc3339()),
            evidence: RolloutEvidence {
                source: RolloutEvidenceSource::Event,
                object: object.clone(),
                path: format!("Event {name}"),
            },
        },
    ))
}
