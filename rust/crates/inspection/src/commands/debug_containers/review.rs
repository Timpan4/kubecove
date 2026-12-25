//! What the review says about the container that is about to be added.
use super::container;
use super::target::{self, Processes};
use crate::models::{DebugPodTarget, DebugSecuritySetting};
use k8s_openapi::api::core::v1::{EphemeralContainer, Pod};
use serde_json::Value;

pub(super) const PERSISTENCE: &str = "This container stays in the Pod until the Pod is deleted. Kubernetes cannot remove or change it. Ending its shell stops it, and it never restarts.";

const NODE_PROCESSES: &str = "This Pod sets hostPID, so the shell sees every process on the Node, also when a target container is chosen. With enough rights it can reach the Node's files and the Secrets of other Pods.";
const NODE_NETWORK: &str = "This Pod sets hostNetwork, so the shell uses the Node's network. It can reach services that listen only on the Node itself.";
const NODE_IPC: &str = "This Pod sets hostIPC, so the shell shares the shared memory and message queues of the Node's processes.";

/// Fields that the API server fills in when a request leaves them out.
const SERVER_DEFAULTS: [&str; 4] = [
    "imagePullPolicy",
    "resources",
    "terminationMessagePath",
    "terminationMessagePolicy",
];

pub(super) fn effect(pod: &Pod, target: &DebugPodTarget, added: &EphemeralContainer) -> String {
    let command = added.command.as_deref().unwrap_or_default().join(" ");
    let network = if target::uses_node_network(pod) {
        "uses the network of the Node"
    } else {
        "shares the Pod's network"
    };
    let processes = match target::processes(pod, added.target_container_name.as_deref()) {
        Processes::Node => "every process on the Node".to_string(),
        Processes::Pod => "the processes of every container in the Pod".to_string(),
        Processes::Container(name) => format!("the processes of {name}"),
        Processes::Own => "only its own processes".to_string(),
    };
    format!(
        "Add the ephemeral container {} to {}. It runs {command}, {network} and sees {processes}.",
        added.name,
        target::title(target)
    )
}

pub(super) fn warnings(pod: &Pod, added: &EphemeralContainer) -> Vec<String> {
    let mut warnings = Vec::new();
    let image = added.image.as_deref().unwrap_or_default();
    let joined = added.target_container_name.as_deref();
    match target::processes(pod, joined) {
        Processes::Node => warnings.push(NODE_PROCESSES.into()),
        Processes::Pod => warnings.push("The shell may read the environment and files of every container in the Pod through their processes, including mounted Secrets.".into()),
        Processes::Container(name) => warnings.push(format!("The shell may read the environment and files of {name} through its processes, including mounted Secrets.")),
        Processes::Own => {}
    }
    if target::uses_node_network(pod) {
        warnings.push(NODE_NETWORK.into());
    }
    let spec = pod.spec.as_ref();
    if spec.and_then(|spec| spec.host_ipc).unwrap_or_default() {
        warnings.push(NODE_IPC.into());
    }
    if let Some(name) = joined
        && !target::is_running(pod, name)
    {
        warnings.push(format!(
            "{name} is not running, so the debug container may not start until it does."
        ));
    }
    if pod_refuses_root(pod) && !sets_user(added) {
        warnings.push("The Pod does not allow root, so an image that runs as root does not start. The restricted profile sets another user.".into());
    }
    if !container::is_vetted(image) {
        warnings.push("This image is not on KubeCove's list. Use one that you trust.".into());
    }
    if container::is_floating(image) {
        warnings
            .push("This image has no fixed version, so a later pull can run other content.".into());
    }
    if let Some(owner) = pod
        .metadata
        .owner_references
        .iter()
        .flatten()
        .find(|owner| owner.controller == Some(true))
    {
        warnings.push(format!(
            "{} {} controls this Pod. Its template does not change, and a replacement Pod has no debug container.",
            owner.kind, owner.name
        ));
    }
    warnings
}

/// An ephemeral container inherits the Pod's user settings.
fn pod_refuses_root(pod: &Pod) -> bool {
    pod.spec
        .as_ref()
        .and_then(|spec| spec.security_context.as_ref())
        .is_some_and(|security| {
            security.run_as_non_root == Some(true) && security.run_as_user.is_none()
        })
}

fn sets_user(added: &EphemeralContainer) -> bool {
    added
        .security_context
        .as_ref()
        .is_some_and(|security| security.run_as_user.is_some())
}

/// Every value below `securityContext`, one line each.
pub(super) fn security(admitted: &Value) -> Vec<DebugSecuritySetting> {
    let mut settings = Vec::new();
    if let Some(context) = admitted.get("securityContext") {
        flatten(String::new(), context, &mut settings);
    }
    settings.sort_by(|left, right| left.field.cmp(&right.field));
    settings
}

fn flatten(field: String, value: &Value, settings: &mut Vec<DebugSecuritySetting>) {
    let text = match value {
        Value::Object(fields) => {
            for (key, value) in fields {
                let field = if field.is_empty() {
                    key.clone()
                } else {
                    format!("{field}.{key}")
                };
                flatten(field, value, settings);
            }
            return;
        }
        Value::Array(items) => items.iter().map(plain).collect::<Vec<_>>().join(", "),
        _ => plain(value),
    };
    settings.push(DebugSecuritySetting { field, value: text });
}

fn plain(value: &Value) -> String {
    value
        .as_str()
        .map_or_else(|| value.to_string(), str::to_string)
}

/// Names only: a value that admission injected, such as an environment variable, can be secret.
pub(super) fn admission_changes(requested: &Value, admitted: &Value) -> Vec<String> {
    let mut changes: Vec<_> = admitted
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(field, value)| {
            requested.get(field.as_str()) != Some(*value)
                && !is_empty(value)
                && !(SERVER_DEFAULTS.contains(&field.as_str())
                    && requested.get(field.as_str()).is_none())
        })
        .map(|(field, _)| field.clone())
        .collect();
    let removed = requested
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(field, _)| admitted.get(field.as_str()).is_none_or(is_empty))
        .map(|(field, _)| field.clone());
    changes.extend(removed);
    changes.sort();
    changes.dedup();
    changes
}

fn is_empty(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::Array(items) => items.is_empty(),
        Value::Object(fields) => fields.is_empty(),
        _ => false,
    }
}
