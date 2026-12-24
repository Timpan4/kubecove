use super::{LogSourceKey, MAX_AGGREGATED_LOG_SOURCES, owner::PodOwner};
use crate::commands::helpers::StatefulSetTarget;
use crate::models::{
    AggregatedLogStreamRequest, AppError, AppErrorKind, LogPodSelection, LogSourceSelection,
    LogSourceStatus,
};
use k8s_openapi::{
    api::{
        apps::v1::{Deployment, StatefulSet},
        core::v1::{Pod, Service},
    },
    apimachinery::pkg::apis::meta::v1::LabelSelector,
};
use kube::{
    Client,
    api::{Api, WatchEvent},
};
use std::collections::{BTreeMap, HashSet};

pub(super) async fn resolve_target_selector(
    client: Client,
    request: &AggregatedLogStreamRequest,
) -> Result<(String, PodOwner), AppError> {
    match request.target_kind.as_str() {
        "Deployment" => {
            let deployments: Api<Deployment> = Api::namespaced(client, &request.namespace);
            let deployment = deployments
                .get(&request.target_name)
                .await
                .map_err(AppError::from)?;
            let uid = deployment
                .metadata
                .uid
                .filter(|uid| !uid.trim().is_empty())
                .ok_or_else(|| {
                    AppError::new("Deployment is missing its UID", AppErrorKind::Cluster)
                })?;
            Ok((
                selector_from_label_selector(&deployment.spec.selector)?,
                PodOwner::deployment(uid),
            ))
        }
        "StatefulSet" => {
            let sets: Api<StatefulSet> = Api::namespaced(client, &request.namespace);
            let set = sets
                .get(&request.target_name)
                .await
                .map_err(AppError::from)?;
            let target = StatefulSetTarget::from_set(&set)?;
            Ok((target.selector.clone(), PodOwner::StatefulSet(target)))
        }
        "Service" => {
            let services: Api<Service> = Api::namespaced(client, &request.namespace);
            let service = services
                .get(&request.target_name)
                .await
                .map_err(AppError::from)?;
            Ok((service_label_selector(&service)?, PodOwner::Selector))
        }
        _ => Err(AppError::new(
            "aggregated logs support Deployment, StatefulSet and selector-backed Service targets",
            AppErrorKind::Validation,
        )),
    }
}

fn selector_from_label_selector(selector: &LabelSelector) -> Result<String, AppError> {
    let mut parts = Vec::new();
    if let Some(labels) = &selector.match_labels {
        parts.extend(labels.iter().map(|(key, value)| format!("{key}={value}")));
    }
    if let Some(expressions) = &selector.match_expressions {
        for expression in expressions {
            let values = expression.values.clone().unwrap_or_default();
            match expression.operator.as_str() {
                "In" => {
                    if values.is_empty() {
                        return Err(AppError::new(
                            "Deployment selector In expression needs values",
                            AppErrorKind::Validation,
                        ));
                    }
                    parts.push(format!("{} in ({})", expression.key, values.join(",")));
                }
                "NotIn" => {
                    if values.is_empty() {
                        return Err(AppError::new(
                            "Deployment selector NotIn expression needs values",
                            AppErrorKind::Validation,
                        ));
                    }
                    parts.push(format!("{} notin ({})", expression.key, values.join(",")));
                }
                "Exists" => parts.push(expression.key.clone()),
                "DoesNotExist" => parts.push(format!("!{}", expression.key)),
                operator => {
                    return Err(AppError::new(
                        format!("unsupported Deployment selector operator: {operator}"),
                        AppErrorKind::Validation,
                    ));
                }
            }
        }
    }
    if parts.is_empty() {
        return Err(AppError::new(
            "Deployment selector is empty",
            AppErrorKind::Validation,
        ));
    }
    Ok(parts.join(","))
}

fn service_label_selector(service: &Service) -> Result<String, AppError> {
    let spec = service
        .spec
        .as_ref()
        .ok_or_else(|| AppError::new("service spec is unavailable", AppErrorKind::Logs))?;
    if matches!(spec.type_.as_deref(), Some("ExternalName")) {
        return Err(AppError::new(
            "ExternalName Services do not have pod logs",
            AppErrorKind::Validation,
        ));
    }
    let selector = spec
        .selector
        .as_ref()
        .filter(|selector| !selector.is_empty())
        .ok_or_else(|| {
            AppError::new(
                "aggregated Service logs require a selector-backed Service",
                AppErrorKind::Validation,
            )
        })?;
    Ok(map_label_selector(selector))
}

fn map_label_selector(selector: &BTreeMap<String, String>) -> String {
    selector
        .iter()
        .map(|(key, value)| format!("{key}={value}"))
        .collect::<Vec<_>>()
        .join(",")
}

struct PodContainers {
    uid: Option<String>,
    names: Vec<String>,
    /// The controller whose own owner decides whether the Pod is the workload's.
    replica_set: Option<String>,
    /// Missing from the first list, so following it needs a verified owner.
    joined: bool,
    /// Its containers may still run and log until the Pod is deleted.
    terminating: bool,
}

#[derive(Default)]
pub(super) struct PodSources {
    owner: PodOwner,
    containers: BTreeMap<String, PodContainers>,
    total: usize,
    /// Whether the first list was read.
    listed: bool,
}

/// The sources to read, and those left out with the reason.
pub(super) struct Selected {
    /// Sorted, at most `MAX_AGGREGATED_LOG_SOURCES`.
    pub(super) active: Vec<LogSourceKey>,
    pub(super) left_out: Vec<(LogSourceKey, LogSourceStatus)>,
    /// Selected sources, those over the limit included.
    pub(super) wanted: usize,
}

impl PodSources {
    fn uid(&self, name: &str) -> Option<&str> {
        self.containers.get(name)?.uid.as_deref()
    }

    #[cfg(test)]
    pub(super) fn total(&self) -> usize {
        self.total
    }

    pub(super) fn for_owner(owner: PodOwner) -> Self {
        Self {
            owner,
            ..Self::default()
        }
    }

    /// Reads who owns `pods`, so `replace` and `apply` can tell the workload's own.
    pub(super) async fn verify(&mut self, client: &Client, namespace: &str, pods: &[Pod]) -> bool {
        let settled = self.owner.verify(client, namespace, pods).await;
        if settled {
            // One answer covers every Pod of the ReplicaSet, not only those in `pods`.
            let owner = &self.owner;
            self.containers
                .retain(|_, pod| !owner.disowns(pod.replica_set.as_deref()));
            self.total = self.containers.values().map(|pod| pod.names.len()).sum();
        }
        settled
    }

    /// Why the source's Pod only matches by labels.
    pub(super) fn unverified(&self, source: &LogSourceKey) -> Option<&str> {
        let pod = self.containers.get(&source.pod_name)?;
        self.owner.unverified(pod.replica_set.as_deref())
    }

    #[cfg(any(test, feature = "bench-support"))]
    pub(super) fn from_pods(pods: &[Pod]) -> Self {
        let mut sources = Self::default();
        sources.replace(pods);
        sources
    }

    /// Drops the Pods the list omits. A known Pod that is terminating stays.
    pub(super) fn replace(&mut self, pods: &[Pod]) {
        if !self.containers.is_empty() {
            let listed: HashSet<&str> = pods.iter().filter_map(pod_name).collect();
            self.containers
                .retain(|name, _| listed.contains(name.as_str()));
            self.total = self.containers.values().map(|pod| pod.names.len()).sum();
        }
        for pod in pods {
            self.update(pod);
        }
        self.listed = true;
    }

    pub(super) fn apply(&mut self, event: WatchEvent<Pod>) -> bool {
        match event {
            WatchEvent::Added(pod) | WatchEvent::Modified(pod) => self.update(&pod),
            WatchEvent::Deleted(pod) => pod_name(&pod).is_some_and(|name| {
                self.uid(name) == pod.metadata.uid.as_deref() && self.remove(name)
            }),
            WatchEvent::Bookmark(_) | WatchEvent::Error(_) => false,
        }
    }

    fn update(&mut self, pod: &Pod) -> bool {
        let Some(name) = pod_name(pod) else {
            return false;
        };
        if !self.owner.owns(&pod.metadata) {
            return self.remove(name);
        }
        if pod.metadata.deletion_timestamp.is_some() {
            return match self.containers.get_mut(name) {
                Some(known) if known.uid == pod.metadata.uid => {
                    !std::mem::replace(&mut known.terminating, true)
                }
                _ => self.remove(name),
            };
        }
        let Some(spec) = pod.spec.as_ref() else {
            return self.remove(name);
        };
        let containers = spec
            .containers
            .iter()
            .map(|container| container.name.trim())
            .filter(|name| !name.is_empty());
        let previous = self.containers.get(name);
        let same_pod = previous.is_none_or(|entry| entry.uid == pod.metadata.uid);
        let joined = match previous {
            Some(entry) if same_pod => entry.joined,
            _ => self.listed,
        };
        let previous = previous.map_or(&[][..], |entry| entry.names.as_slice());
        if same_pod && containers.clone().eq(previous.iter().map(String::as_str)) {
            return false;
        }
        let mut containers = containers.map(str::to_owned).collect::<Vec<_>>();
        containers.sort_unstable();
        if same_pod && containers.as_slice() == previous {
            return false;
        }
        self.total = self.total - previous.len() + containers.len();
        if containers.is_empty() {
            self.containers.remove(name);
        } else {
            self.containers.insert(
                name.to_owned(),
                PodContainers {
                    uid: pod.metadata.uid.clone(),
                    names: containers,
                    replica_set: self.owner.replica_set(&pod.metadata).map(str::to_owned),
                    joined,
                    terminating: false,
                },
            );
        }
        true
    }

    fn remove(&mut self, name: &str) -> bool {
        if let Some(previous) = self.containers.remove(name) {
            self.total -= previous.names.len();
            true
        } else {
            false
        }
    }

    /// Whether the source's Pod is shutting down. Its log is read on, but never opened.
    pub(super) fn terminating(&self, source: &LogSourceKey) -> bool {
        self.containers.get(&source.pod_name).is_some_and(|pod| {
            pod.terminating && pod.uid.as_deref().unwrap_or_default() == source.pod_uid
        })
    }

    /// Sources in `current` keep their place at the limit, so a Pod that joins
    /// never stops the stream of one already read. A terminating Pod keeps only those.
    pub(super) fn select(
        &self,
        selection: &LogSourceSelection,
        current: &[LogSourceKey],
    ) -> Selected {
        let (uids, listed) = match &selection.pods {
            LogPodSelection::Follow { excluded } => (excluded, LogSourceStatus::Excluded),
            LogPodSelection::Pinned { uids } => (uids, LogSourceStatus::NotFollowed),
        };
        let uids: HashSet<&str> = uids.iter().map(String::as_str).collect();
        let mut selected = Selected {
            active: Vec::new(),
            left_out: Vec::new(),
            wanted: 0,
        };
        let mut added = Vec::new();
        for (pod, containers) in &self.containers {
            let uid = containers.uid.as_deref().unwrap_or_default();
            let follow = listed == LogSourceStatus::Excluded;
            let pod_left_out = uids.contains(uid) == follow;
            // Labels alone must not attach a Pod that nobody chose.
            let unverified = follow
                && containers.joined
                && self
                    .owner
                    .unverified(containers.replica_set.as_deref())
                    .is_some();
            for container in &containers.names {
                let key = LogSourceKey {
                    pod_name: pod.clone(),
                    pod_uid: uid.to_owned(),
                    container: container.clone(),
                };
                if pod_left_out {
                    selected.left_out.push((key, listed));
                } else if selection.excluded_containers.contains(container) {
                    selected.left_out.push((key, LogSourceStatus::Excluded));
                } else if unverified {
                    selected.left_out.push((key, LogSourceStatus::Unverified));
                } else if current.binary_search(&key).is_ok() {
                    selected.active.push(key);
                } else if !containers.terminating {
                    added.push(key);
                }
            }
        }
        selected.wanted = selected.active.len() + added.len();
        let room = MAX_AGGREGATED_LOG_SOURCES.saturating_sub(selected.active.len());
        let over = added.split_off(room.min(added.len()));
        selected.left_out.extend(
            over.into_iter()
                .map(|key| (key, LogSourceStatus::OverLimit)),
        );
        selected.active.append(&mut added);
        selected.active.sort_unstable();
        selected
    }

    #[cfg(any(test, feature = "bench-support"))]
    pub(super) fn selected(&self) -> Vec<LogSourceKey> {
        self.select(&LogSourceSelection::default(), &[]).active
    }
}

fn pod_name(pod: &Pod) -> Option<&str> {
    pod.metadata
        .name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
}

#[cfg(feature = "bench-support")]
pub fn benchmark_log_sources_from_pods(pods: &[Pod]) -> (Vec<LogSourceKey>, usize) {
    let sources = PodSources::from_pods(pods);
    (sources.selected(), sources.total)
}

#[cfg(test)]
mod tests {
    use super::*;
    use k8s_openapi::{
        api::core::v1::ServiceSpec, apimachinery::pkg::apis::meta::v1::LabelSelectorRequirement,
    };

    #[test]
    fn deployment_selector_supports_match_labels_and_expressions() {
        let selector = LabelSelector {
            match_labels: Some(BTreeMap::from([(
                "app.kubernetes.io/name".to_string(),
                "api".to_string(),
            )])),
            match_expressions: Some(vec![
                LabelSelectorRequirement {
                    key: "tier".to_string(),
                    operator: "In".to_string(),
                    values: Some(vec!["web".to_string(), "worker".to_string()]),
                },
                LabelSelectorRequirement {
                    key: "canary".to_string(),
                    operator: "DoesNotExist".to_string(),
                    values: None,
                },
            ]),
        };

        assert_eq!(
            selector_from_label_selector(&selector).expect("selector"),
            "app.kubernetes.io/name=api,tier in (web,worker),!canary",
        );
    }

    #[test]
    fn deployment_selector_rejects_empty_or_invalid_expressions() {
        assert_eq!(
            selector_from_label_selector(&LabelSelector::default())
                .expect_err("empty selector")
                .message,
            "Deployment selector is empty",
        );
        let selector = LabelSelector {
            match_labels: None,
            match_expressions: Some(vec![LabelSelectorRequirement {
                key: "tier".to_string(),
                operator: "In".to_string(),
                values: None,
            }]),
        };
        assert_eq!(
            selector_from_label_selector(&selector)
                .expect_err("missing values")
                .message,
            "Deployment selector In expression needs values",
        );
    }

    #[test]
    fn service_selector_requires_selector_backed_service() {
        let selector = BTreeMap::from([
            ("app".to_string(), "api".to_string()),
            ("tier".to_string(), "web".to_string()),
        ]);
        let service = Service {
            spec: Some(ServiceSpec {
                selector: Some(selector),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(
            service_label_selector(&service).expect("selector"),
            "app=api,tier=web",
        );

        let empty = Service {
            spec: Some(ServiceSpec {
                selector: None,
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(
            service_label_selector(&empty)
                .expect_err("selectorless")
                .kind,
            AppErrorKind::Validation,
        );
    }
}
