//! Attach to one debug container of the confirmed Pod (ADR 0048).
use crate::commands::pod_identity::confirm_pod;
use k8s_openapi::api::core::v1::Pod;
use kube::api::{Api, AttachParams, AttachedProcess};
use kube::client::UpgradeConnectionError;

use super::validation::ValidatedPodExecRequest;

/// Attach addresses a Pod by name, so the Pod and the container are checked first, also when a
/// lost terminal attaches again.
pub(super) async fn open_attach(
    pods: &Api<Pod>,
    request: &ValidatedPodExecRequest,
    params: &AttachParams,
) -> Result<AttachedProcess, String> {
    let (Some(uid), Some(container)) = (&request.pod_uid, &request.container) else {
        return Err("An exact Pod and debug container are required.".into());
    };
    let pod = confirm_pod(pods, &request.pod_name, uid).await?;
    attachable(&pod, container)?;
    pods.attach(&request.pod_name, params)
        .await
        .map_err(|error| {
            if denied(&error) {
                format!(
                    "Kubernetes denied attaching to Pods in {}. It takes get and create on pods/attach.",
                    request.namespace
                )
            } else {
                error.to_string()
            }
        })
}

/// The client reports the refused upgrade as the API's answer, or as a failed switch of protocol.
fn denied(error: &kube::Error) -> bool {
    match error {
        kube::Error::Api(status) => status.code == 403,
        kube::Error::UpgradeConnection(UpgradeConnectionError::ProtocolSwitch(status)) => {
            status.as_u16() == 403
        }
        _ => false,
    }
}

/// Only an ephemeral container that runs with a terminal. Input to any other container would reach
/// the application itself.
fn attachable(pod: &Pod, name: &str) -> Result<(), String> {
    let container = pod
        .spec
        .iter()
        .filter_map(|spec| spec.ephemeral_containers.as_ref())
        .flatten()
        .find(|container| container.name == name)
        .ok_or_else(|| format!("{name} is not a debug container of this Pod."))?;
    if container.stdin != Some(true) || container.tty != Some(true) {
        return Err(format!("{name} has no terminal to attach to."));
    }
    let state = pod
        .status
        .iter()
        .filter_map(|status| status.ephemeral_container_statuses.as_ref())
        .flatten()
        .find(|status| status.name == name)
        .and_then(|status| status.state.as_ref());
    match state {
        Some(state) if state.running.is_some() => Ok(()),
        Some(state) if state.terminated.is_some() => {
            Err(format!("{name} has ended. Add a new debug container."))
        }
        _ => Err(format!("{name} is not running yet.")),
    }
}

#[cfg(test)]
mod tests {
    use super::super::{PodExecRegistry, registry::session_summary, validation::validate_attach};
    use super::*;
    use crate::commands::LiveSessionScope;
    use crate::models::{
        DebugAttachRequest, DebugPodTarget, LiveSessionCleanupRequest, PodExecTerminalSize,
    };
    use http::{Request, Response};
    use kube::{Client, client::Body};
    use serde_json::{Value, json};

    fn request(container: &str) -> DebugAttachRequest {
        DebugAttachRequest {
            target: DebugPodTarget {
                cluster_context: "kind-dev".into(),
                namespace: "default".into(),
                pod_name: "api-0".into(),
                pod_uid: "one".into(),
            },
            container: container.into(),
            terminal_size: PodExecTerminalSize { cols: 80, rows: 24 },
            kubeconfig_env_var: None,
        }
    }

    fn pod(uid: &str, state: &Value) -> Value {
        json!({
            "metadata": { "name": "api-0", "uid": uid },
            "spec": {
                "containers": [{ "name": "app", "image": "app:1", "stdin": true, "tty": true }],
                "ephemeralContainers": [
                    { "name": "debug", "image": "tools:1", "stdin": true, "tty": true },
                    { "name": "silent", "image": "tools:1" },
                ],
            },
            "status": { "ephemeralContainerStatuses": [{
                "name": "debug", "image": "tools:1", "imageID": "", "ready": false, "restartCount": 0, "state": state,
            }] },
        })
    }

    /// Answers the Pod read, and the attach with 403 when it is sent.
    async fn attach(container: &str, pod: Value) -> (String, Option<String>) {
        let (request, _) = validate_attach(&request(container)).expect("valid attach");
        let (service, mut requests) = tower_test::mock::pair::<Request<Body>, Response<Body>>();
        let pods = Api::namespaced(Client::new(service, "default"), "default");
        let params = AttachParams::interactive_tty().container(container);
        let server = tokio::spawn(async move {
            let (read, reply) = requests.next_request().await.expect("Pod read");
            assert_eq!(read.uri().path(), "/api/v1/namespaces/default/pods");
            let body = json!({ "metadata": {}, "items": [pod] }).to_string();
            reply.send_response(Response::new(Body::from(body.into_bytes())));
            let (sent, reply) = requests.next_request().await?;
            reply.send_response(
                Response::builder()
                    .status(403)
                    .body(Body::empty())
                    .expect("response"),
            );
            Some(sent.uri().to_string())
        });
        let error = open_attach(&pods, &request, &params)
            .await
            .err()
            .expect("no terminal in this test");
        drop(pods);
        (error, server.await.expect("server"))
    }

    // Failure mode: keystrokes reach another Pod, the application, or a container that ended.
    #[tokio::test]
    async fn attach_reaches_only_a_running_debug_container_of_the_same_pod() {
        let running = json!({ "running": {} });
        for (container, pod, refusal) in [
            ("debug", pod("two", &running), "The Pod was replaced."),
            (
                "app",
                pod("one", &running),
                "app is not a debug container of this Pod.",
            ),
            (
                "silent",
                pod("one", &running),
                "silent has no terminal to attach to.",
            ),
            (
                "debug",
                pod(
                    "one",
                    &json!({ "waiting": { "reason": "ImagePullBackOff" } }),
                ),
                "debug is not running yet.",
            ),
            (
                "debug",
                pod("one", &json!({ "terminated": { "exitCode": 0 } })),
                "debug has ended. Add a new debug container.",
            ),
        ] {
            let (error, sent) = attach(container, pod).await;
            assert_eq!(error, refusal);
            assert_eq!(sent, None, "{refusal}");
        }
    }

    #[tokio::test]
    async fn attach_names_the_exact_container_and_a_denied_permission() {
        let (error, sent) = attach("debug", pod("one", &json!({ "running": {} }))).await;
        let sent = sent.expect("attach request");
        assert!(sent.contains("/pods/api-0/attach?"), "{sent}");
        assert!(sent.contains("container=debug"), "{sent}");
        assert!(error.contains("get and create on pods/attach"), "{error}");
    }

    #[test]
    fn an_attach_needs_the_exact_pod_container_and_size() {
        let mut no_uid = request("debug");
        no_uid.target.pod_uid = " ".into();
        let mut too_large = request("debug");
        too_large.terminal_size.cols = 501;
        for invalid in [no_uid, too_large, request("")] {
            validate_attach(&invalid).expect_err("invalid attach");
        }
    }

    // Failure mode: an attached terminal outlives the workspace that opened it.
    #[test]
    fn an_attached_session_is_listed_and_cleaned_up_as_an_exec_session() {
        let (request, _) = validate_attach(&request("debug")).expect("valid attach");
        let registry = PodExecRegistry::default();
        registry.insert_summary_for_test(session_summary("attached".into(), &request));
        let listed = registry.list();
        assert!(listed[0].attach);
        assert_eq!(listed[0].command, Vec::<String>::new());
        let scope = LiveSessionScope::new(LiveSessionCleanupRequest {
            allowed_cluster_contexts: Vec::new(),
            kubeconfig_source_key: "kubeconfigSource=current".into(),
        })
        .expect("valid scope");
        assert_eq!(registry.stop_outside_scope(&scope), ["attached"]);
    }
}
