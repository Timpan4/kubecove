//! Which Pods can get a debug container, and which of their containers it can join.
use crate::commands::helpers::{validate_namespace, validate_path_segment};
use crate::models::{AppError, AppErrorKind, DebugPodTarget, DebugTargetContainer};
use k8s_openapi::api::core::v1::Pod;
use kube::api::Api;

/// The kubelet sets it on the API copy of a static Pod.
const MIRROR_ANNOTATION: &str = "kubernetes.io/config.mirror";
const DEFAULT_CONTAINER_ANNOTATION: &str = "kubectl.kubernetes.io/default-container";
const REPLACED: &str = "The Pod was replaced. Open the new Pod to add a debug container.";

pub(super) struct Live {
    pub(super) pod: Pod,
    pub(super) resource_version: String,
}

pub(super) fn validate(target: &DebugPodTarget) -> Result<(), AppError> {
    if target.cluster_context.trim().is_empty() || target.pod_uid.trim().is_empty() {
        return Err(AppError::new(
            "An exact Pod is required.",
            AppErrorKind::Validation,
        ));
    }
    validate_namespace(Some(&target.namespace))?;
    validate_path_segment(&target.pod_name, "Pod name")
}

pub(super) fn title(target: &DebugPodTarget) -> String {
    format!("Pod {}/{}", target.namespace, target.pod_name)
}

pub(super) async fn read(pods: &Api<Pod>, target: &DebugPodTarget) -> Result<Live, AppError> {
    let pod = pods.get_opt(&target.pod_name).await?.ok_or_else(|| {
        AppError::new(
            format!("{} is gone.", title(target)),
            AppErrorKind::NotFound,
        )
    })?;
    if pod.metadata.uid.as_deref() != Some(target.pod_uid.as_str()) {
        return Err(AppError::new(REPLACED, AppErrorKind::Validation));
    }
    let resource_version = pod
        .metadata
        .resource_version
        .clone()
        .filter(|version| !version.is_empty())
        .ok_or_else(|| {
            AppError::new(
                format!("{} has no resourceVersion.", title(target)),
                AppErrorKind::InvalidResource,
            )
        })?;
    Ok(Live {
        pod,
        resource_version,
    })
}

/// Why the Pod's own state rules out a debug container. The change lasts as long as the Pod, so a
/// container that could never start is refused before the review.
pub(super) fn blocked(pod: &Pod, target: &DebugPodTarget) -> Option<String> {
    let title = title(target);
    if annotation(pod, MIRROR_ANNOTATION).is_some() {
        return Some(format!(
            "{title} is a mirror Pod. The kubelet runs it from a file on its Node, so Kubernetes cannot add a container to it."
        ));
    }
    if pod.metadata.deletion_timestamp.is_some() {
        return Some(format!("{title} is being deleted."));
    }
    let phase = pod
        .status
        .as_ref()
        .and_then(|status| status.phase.as_deref());
    if matches!(phase, Some("Succeeded" | "Failed")) {
        return Some(format!(
            "{title} has finished, so a new container cannot start in it."
        ));
    }
    let spec = pod.spec.as_ref()?;
    if spec.node_name.as_deref().is_none_or(str::is_empty) {
        return Some(format!(
            "{title} is not on a Node yet, so a new container cannot start in it."
        ));
    }
    let windows = spec.os.as_ref().is_some_and(|os| os.name == "windows")
        || spec
            .node_selector
            .as_ref()
            .and_then(|selector| selector.get("kubernetes.io/os"))
            .is_some_and(|os| os == "windows");
    windows.then(|| {
        format!("{title} runs on Windows. KubeCove has debug containers for Linux Pods only.")
    })
}

/// The app containers and the sidecars. Other init containers end before the Pod runs.
pub(super) fn containers(pod: &Pod) -> Vec<DebugTargetContainer> {
    let Some(spec) = &pod.spec else {
        return Vec::new();
    };
    let sidecars = spec
        .init_containers
        .iter()
        .flatten()
        .filter(|container| container.restart_policy.as_deref() == Some("Always"));
    spec.containers
        .iter()
        .chain(sidecars)
        .map(|container| DebugTargetContainer {
            running: is_running(pod, &container.name),
            name: container.name.clone(),
        })
        .collect()
}

pub(super) fn default_container(pod: &Pod) -> Option<String> {
    let containers = containers(pod);
    let annotated = annotation(pod, DEFAULT_CONTAINER_ANNOTATION);
    containers
        .iter()
        .find(|container| Some(container.name.as_str()) == annotated)
        .or_else(|| containers.first())
        .map(|container| container.name.clone())
}

/// Whose processes a debug container sees.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Processes<'a> {
    Node,
    Pod,
    Container(&'a str),
    Own,
}

impl Processes<'_> {
    pub(super) fn label(self) -> String {
        match self {
            Self::Node => "Node".into(),
            Self::Pod => "Every container in the Pod".into(),
            Self::Container(name) => name.into(),
            Self::Own => "Not shared".into(),
        }
    }
}

/// The kubelet uses the target container only when the Pod sets no process namespace itself.
pub(super) fn processes<'a>(pod: &Pod, joined: Option<&'a str>) -> Processes<'a> {
    let spec = pod.spec.as_ref();
    if spec.and_then(|spec| spec.host_pid).unwrap_or_default() {
        Processes::Node
    } else if spec
        .and_then(|spec| spec.share_process_namespace)
        .unwrap_or_default()
    {
        Processes::Pod
    } else {
        joined.map_or(Processes::Own, Processes::Container)
    }
}

pub(super) fn uses_node_network(pod: &Pod) -> bool {
    pod.spec
        .as_ref()
        .and_then(|spec| spec.host_network)
        .unwrap_or_default()
}

pub(super) fn is_running(pod: &Pod, name: &str) -> bool {
    pod.status
        .iter()
        .flat_map(|status| [&status.container_statuses, &status.init_container_statuses])
        .flatten()
        .flatten()
        .find(|status| status.name == name)
        .and_then(|status| status.state.as_ref())
        .is_some_and(|state| state.running.is_some())
}

fn annotation<'a>(pod: &'a Pod, key: &str) -> Option<&'a str> {
    pod.metadata
        .annotations
        .as_ref()?
        .get(key)
        .map(String::as_str)
}
