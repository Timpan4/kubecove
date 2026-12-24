//! Projects controller Deployments, `StatefulSets` and their Pods. It keeps
//! names, counts, images and reasons, never environment, arguments or messages.

use super::catalog;
use crate::commands::helpers::k8s_timestamp_to_datetime;
use crate::models::{
    GitOpsController, GitOpsControllerState, GitOpsFailingContainer, GitOpsProvider,
    GitOpsTransitionSource, GitOpsVersionSource,
};
use chrono::{DateTime, SecondsFormat, Utc};
use k8s_openapi::api::apps::v1::{Deployment, StatefulSet};
use k8s_openapi::api::core::v1::{ContainerStatus, Pod, PodTemplateSpec};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::{LabelSelector, ObjectMeta, Time};

/// The parts of a Deployment or `StatefulSet` the projection reads.
pub(super) struct Workload {
    kind: &'static str,
    pub metadata: ObjectMeta,
    pub selector: LabelSelector,
    desired: i32,
    ready: i32,
    observed_generation: Option<i64>,
    /// The current rollout stopped, while Pods of an earlier template can still be ready.
    rollout_failed: bool,
    /// Pods of an earlier template still stand in for the current one.
    outdated: bool,
    available_since: Option<Time>,
    /// Each container's name and image.
    images: Vec<(String, Option<String>)>,
}

fn images(template: PodTemplateSpec) -> Vec<(String, Option<String>)> {
    template
        .spec
        .into_iter()
        .flat_map(|spec| spec.containers)
        .map(|container| (container.name, container.image))
        .collect()
}

/// Whether the current template has too few Pods, or an earlier one still has some, which can be
/// the ones that are ready.
fn outdated(desired: i32, replicas: i32, updated: Option<i32>) -> bool {
    let updated = updated.unwrap_or(0);
    updated < desired || updated < replicas
}

impl From<Deployment> for Workload {
    fn from(deployment: Deployment) -> Self {
        let spec = deployment.spec;
        let status = deployment.status.unwrap_or_default();
        let desired = spec.replicas.unwrap_or(1);
        Self {
            kind: "Deployment",
            metadata: deployment.metadata,
            selector: spec.selector,
            desired,
            outdated: outdated(
                desired,
                status.replicas.unwrap_or(0),
                status.updated_replicas,
            ),
            ready: status.ready_replicas.unwrap_or(0),
            observed_generation: status.observed_generation,
            rollout_failed: status.conditions.iter().flatten().any(|condition| {
                condition.type_.as_deref() == Some("Progressing")
                    && condition.reason.as_deref() == Some("ProgressDeadlineExceeded")
            }),
            available_since: status
                .conditions
                .into_iter()
                .flatten()
                .find(|condition| condition.type_.as_deref() == Some("Available"))
                .and_then(|condition| condition.last_transition_time),
            images: images(spec.template),
        }
    }
}

impl From<StatefulSet> for Workload {
    fn from(set: StatefulSet) -> Self {
        let spec = set.spec;
        let status = set.status.unwrap_or_default();
        let desired = spec.replicas.unwrap_or(1);
        Self {
            kind: "StatefulSet",
            metadata: set.metadata,
            selector: spec.selector,
            desired,
            ready: status.ready_replicas.unwrap_or(0),
            observed_generation: status.observed_generation,
            rollout_failed: false,
            // `OnDelete` and a partition leave Pods of the earlier template in place.
            outdated: outdated(desired, status.replicas, status.updated_replicas),
            available_since: None,
            images: images(spec.template),
        }
    }
}

/// The Pods one controller owns.
pub(super) struct Pods {
    pub items: Vec<Pod>,
    pub partial: bool,
}

impl Workload {
    pub fn identity(&self) -> (&'static str, &str, &str) {
        (
            self.kind,
            self.namespace(),
            self.metadata.name.as_deref().unwrap_or_default(),
        )
    }

    pub fn namespace(&self) -> &str {
        self.metadata.namespace.as_deref().unwrap_or_default()
    }

    pub fn label(&self, key: &str) -> Option<&str> {
        self.metadata
            .labels
            .as_ref()?
            .get(key)
            .map(String::as_str)
            .filter(|value| !value.is_empty())
    }

    pub fn component(&self) -> Option<(GitOpsProvider, &'static str)> {
        catalog::identify(self.metadata.labels.as_ref()?)
    }

    /// `pods` is `None` when they could not be read.
    pub fn controller(&self, component: &str, pods: Option<&Pods>) -> GitOpsController {
        let failing = pods.map_or_default(|pods| failing_containers(&pods.items));
        let (version, version_source) = self.version(component);
        let (last_transition, last_transition_source) = self.last_transition(pods);
        let (kind, namespace, name) = self.identity();
        GitOpsController {
            component: component.to_owned(),
            kind: kind.to_owned(),
            name: name.to_owned(),
            namespace: namespace.to_owned(),
            uid: self.metadata.uid.clone(),
            ready_replicas: self.ready,
            desired_replicas: self.desired,
            state: self.state(!failing.is_empty()),
            version,
            version_source,
            restarts: pods.map(|pods| {
                pods.items
                    .iter()
                    .flat_map(statuses)
                    .fold(0_i32, |total, status| {
                        total.saturating_add(status.restart_count.max(0))
                    })
            }),
            pods_partial: pods.is_some_and(|pods| pods.partial),
            failing,
            last_transition,
            last_transition_source,
        }
    }

    fn state(&self, failing: bool) -> GitOpsControllerState {
        if self.desired == 0 {
            GitOpsControllerState::ScaledToZero
        } else if failing {
            GitOpsControllerState::Degraded
        } else if self.observed_generation < self.metadata.generation {
            // The counts describe an older spec.
            GitOpsControllerState::Unknown
        } else if self.rollout_failed || self.ready < self.desired {
            GitOpsControllerState::Degraded
        } else if self.outdated {
            // The version is the template's, and the ready Pods can run another one.
            GitOpsControllerState::Unknown
        } else {
            GitOpsControllerState::Ready
        }
    }

    fn version(&self, component: &str) -> (Option<String>, GitOpsVersionSource) {
        let from_label = || match self.label(catalog::VERSION) {
            Some(version) => (Some(version.to_owned()), GitOpsVersionSource::VersionLabel),
            None => (None, GitOpsVersionSource::Unavailable),
        };
        let Some(image) = self.controller_image(component) else {
            return from_label();
        };
        let (reference, digest) = match image.split_once('@') {
            Some((reference, _)) => (reference, true),
            None => (image, false),
        };
        // A colon before the last slash separates a registry port, not a tag.
        let file = reference.rsplit('/').next().unwrap_or(reference);
        match file.split_once(':') {
            Some((_, tag)) if !tag.is_empty() => {
                (Some(tag.to_owned()), GitOpsVersionSource::ImageTag)
            }
            _ if digest => (None, GitOpsVersionSource::DigestOnly),
            _ => from_label(),
        }
    }

    /// The image of the container that runs `component`. A Pod with several
    /// containers and no recognized name has none, because an injected sidecar
    /// must not lend the controller its version.
    fn controller_image(&self, component: &str) -> Option<&str> {
        let exact = self
            .images
            .iter()
            .find(|(name, _)| name.strip_prefix("argocd-").unwrap_or(name) == component);
        // A sidecar can carry an alias, so an alias counts only without the component's own name.
        let alias = || {
            self.images.iter().find(|(name, _)| {
                name == "manager"
                    || (component == "dex-server" && name == "dex")
                    || (component == "redis" && name == "haproxy")
            })
        };
        let only = || self.images.first().filter(|_| self.images.len() == 1);
        exact.or_else(alias).or_else(only)?.1.as_deref()
    }

    fn last_transition(
        &self,
        pods: Option<&Pods>,
    ) -> (Option<String>, Option<GitOpsTransitionSource>) {
        let available = self.available_since.as_ref();
        if let Some(time) = available.and_then(|time| k8s_timestamp_to_datetime(&time.0)) {
            return (
                Some(rfc3339(time)),
                Some(GitOpsTransitionSource::DeploymentAvailable),
            );
        }
        let pod_ready = pods
            .into_iter()
            .flat_map(|pods| &pods.items)
            .filter_map(|pod| pod.status.as_ref()?.conditions.as_ref())
            .flatten()
            .filter(|condition| condition.type_ == "Ready")
            .filter_map(|condition| {
                k8s_timestamp_to_datetime(&condition.last_transition_time.as_ref()?.0)
            })
            .max();
        (
            pod_ready.map(rfc3339),
            pod_ready.map(|_| GitOpsTransitionSource::PodReady),
        )
    }
}

fn rfc3339(time: DateTime<Utc>) -> String {
    time.to_rfc3339_opts(SecondsFormat::Secs, true)
}

fn statuses(pod: &Pod) -> impl Iterator<Item = &ContainerStatus> {
    pod.status.iter().flat_map(|status| {
        [
            status.init_container_statuses.as_ref(),
            status.container_statuses.as_ref(),
        ]
        .into_iter()
        .flatten()
        .flatten()
    })
}

/// A waiting container is failing unless it is only starting.
fn failure_reason(status: &ContainerStatus) -> Option<String> {
    let state = status.state.as_ref()?;
    if let Some(waiting) = &state.waiting {
        let reason = waiting.reason.as_deref()?;
        return (!matches!(reason, "ContainerCreating" | "PodInitializing"))
            .then(|| reason.to_owned());
    }
    let terminated = state.terminated.as_ref()?;
    (terminated.exit_code != 0).then(|| {
        let reason = terminated.reason.as_deref().unwrap_or("Terminated");
        format!("{reason} (exit code {})", terminated.exit_code)
    })
}

/// An evicted or shut down Pod stays listed after its replacement runs.
fn is_current(pod: &Pod) -> bool {
    let phase = pod
        .status
        .as_ref()
        .and_then(|status| status.phase.as_deref());
    pod.metadata.deletion_timestamp.is_none() && !matches!(phase, Some("Succeeded" | "Failed"))
}

fn failing_containers(pods: &[Pod]) -> Vec<GitOpsFailingContainer> {
    pods.iter()
        .filter(|pod| is_current(pod))
        .flat_map(|pod| {
            statuses(pod).filter_map(|status| {
                Some(GitOpsFailingContainer {
                    pod: pod.metadata.name.clone().unwrap_or_default(),
                    container: status.name.clone(),
                    reason: failure_reason(status)?,
                })
            })
        })
        .collect()
}
