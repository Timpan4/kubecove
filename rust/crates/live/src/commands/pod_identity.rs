//! Log and exec requests address a Pod by name. These reads tell whether the name still
//! belongs to the Pod the caller chose.
use k8s_openapi::api::core::v1::{ContainerStatus, Pod};
use kube::api::{Api, ListParams};

pub(super) const POD_REPLACED: &str = "The Pod was replaced.";

/// The Pod that has `name` now.
///
/// A list, because a caller that may list Pods is not always allowed to get one. The other way
/// around, the refused list falls back to a get.
pub(super) async fn read_pod(pods: &Api<Pod>, name: &str) -> Result<Option<Pod>, kube::Error> {
    let params = ListParams::default().fields(&format!("metadata.name={name}"));
    match pods.list(&params).await {
        Ok(list) => Ok(list
            .items
            .into_iter()
            .find(|pod| pod.metadata.name.as_deref() == Some(name))),
        Err(kube::Error::Api(status)) if status.code == 403 => pods.get_opt(name).await,
        Err(error) => Err(error),
    }
}

/// Reads the Pod behind `name`. An error says why it is not the one with `uid`.
pub(super) async fn confirm_pod(pods: &Api<Pod>, name: &str, uid: &str) -> Result<Pod, String> {
    let read = tokio::time::timeout(kubecove_kube::REQUEST_READ_TIMEOUT, read_pod(pods, name));
    match read.await {
        Ok(Ok(Some(pod))) if pod.metadata.uid.as_deref() == Some(uid) => Ok(pod),
        Ok(Ok(Some(_))) => Err(POD_REPLACED.into()),
        Ok(Ok(None)) => Err("The Pod is gone.".into()),
        Ok(Err(error)) => Err(format!("Could not check the Pod: {error}")),
        Err(_) => Err("Could not check the Pod: the read timed out.".into()),
    }
}

pub(super) fn container_status<'a>(pod: &'a Pod, container: &str) -> Option<&'a ContainerStatus> {
    let status = pod.status.as_ref()?;
    [
        &status.container_statuses,
        &status.init_container_statuses,
        &status.ephemeral_container_statuses,
    ]
    .into_iter()
    .flatten()
    .flatten()
    .find(|status| status.name == container)
}

/// How often the container restarted, once its status says so.
pub(super) fn container_restarts(pod: &Pod, container: &str) -> Option<i32> {
    container_status(pod, container).map(|status| status.restart_count)
}

/// The run that `previous` logs come from. A container that waits for its next start has not
/// counted it yet, so its count still names the run that ended.
pub(super) fn previous_run(pod: &Pod, container: &str) -> Option<i32> {
    let status = container_status(pod, container)?;
    let waiting = status
        .state
        .as_ref()
        .is_some_and(|state| state.waiting.is_some());
    Some(status.restart_count - i32::from(!waiting)).filter(|run| *run >= 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use http::{Request, Response};
    use kube::client::{Body, Client};
    use serde_json::json;

    #[tokio::test]
    async fn a_pod_is_confirmed_with_either_the_list_or_the_get_permission() {
        let pod = json!({"metadata": {"name": "api", "uid": "one"}});
        let forbidden = json!({"apiVersion": "v1", "kind": "Status", "status": "Failure",
            "reason": "Forbidden", "message": "no", "code": 403});
        let list = |items: &[&serde_json::Value]| json!({"metadata": {}, "items": items});
        for (answers, expected) in [
            (vec![(200, list(&[&pod]))], Ok("one")),
            (
                vec![(403, forbidden.clone()), (200, pod.clone())],
                Ok("one"),
            ),
            (vec![(200, list(&[]))], Err("The Pod is gone.")),
            (
                vec![(403, forbidden.clone()), (403, forbidden.clone())],
                Err("Could not check the Pod"),
            ),
        ] {
            let (service, mut requests) = tower_test::mock::pair::<Request<Body>, Response<Body>>();
            let pods = Api::namespaced(Client::new(service, "default"), "default");
            let server = async {
                for (path, (code, body)) in ["pods", "pods/api"].into_iter().zip(answers) {
                    let (read, reply) = requests.next_request().await.unwrap();
                    assert_eq!(
                        read.uri().path(),
                        format!("/api/v1/namespaces/default/{path}")
                    );
                    reply.send_response(
                        Response::builder()
                            .status(code)
                            .body(Body::from(body.to_string().into_bytes()))
                            .unwrap(),
                    );
                }
            };
            let (read, ()) = tokio::join!(confirm_pod(&pods, "api", "one"), server);
            match expected {
                Ok(uid) => assert_eq!(read.unwrap().metadata.uid.as_deref(), Some(uid)),
                Err(message) => assert!(read.unwrap_err().contains(message), "{message}"),
            }
        }
    }
}
