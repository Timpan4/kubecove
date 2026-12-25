//! Failure modes, written before the code:
//! 1. A change to one kind makes the next map list the other kinds again.
//! 2. A map built from kept rows differs from one that listed everything.
//! 3. Pods come from kept rows, so a map after a Pod change shows the old Pods.
use super::*;
use crate::models::WatchResourceKind;
use http::{Request, Response};
use kube::{Client, client::Body};
use serde_json::json;
use std::sync::Mutex;

type Lists = Arc<Mutex<Vec<String>>>;

/// Serves one object of each kind and records which kinds are listed.
fn cluster(lists: &Lists) -> ListClient {
    let lists = Arc::clone(lists);
    let service = tower::service_fn(move |request: Request<Body>| {
        let plural = request.uri().path().rsplit('/').next().unwrap().to_string();
        let mut spec = json!({
            "selector": { "matchLabels": { "app": "web" } },
            "template": { "metadata": {}, "spec": { "containers": [] } },
            "serviceName": "web", "schedule": "* * * * *", "containers": [],
            "jobTemplate": { "spec": { "template": { "spec": { "containers": [] } } } },
        });
        if plural == "services" {
            spec = json!({ "selector": { "app": "web" } });
        }
        let body = json!({ "metadata": { "resourceVersion": "1" }, "items": [{
            "metadata": { "name": plural, "namespace": "apps", "uid": plural },
            "provisioner": "test",
            "spec": spec,
        }] });
        lists.lock().unwrap().push(plural);
        std::future::ready(Ok::<_, std::convert::Infallible>(Response::new(
            Body::from(body.to_string().into_bytes()),
        )))
    });
    Client::new(service, "default").into()
}

async fn read(reader: &MapReader, lists: &Lists) -> (Vec<String>, Vec<String>) {
    let mut rows = Box::pin(reader.workloads()).await.unwrap();
    rows.append(Arc::new(reader.support().await.unwrap()));
    rows.append(reader.definitions().await.unwrap());
    let rows = rows
        .resources
        .iter()
        .map(|row| format!("{}/{}", row.summary.kind, row.summary.name))
        .collect();
    let mut lists = std::mem::take(&mut *lists.lock().unwrap());
    lists.sort();
    (rows, lists)
}

#[tokio::test]
async fn a_map_lists_pods_and_only_the_other_kinds_that_changed() {
    let lists = Lists::default();
    let store = ClusterLiveStore::default();
    let reader = MapReader::new(cluster(&lists), "dev", &[]);
    let (listed_rows, all) = read(&reader, &lists).await;
    assert_eq!(all.len(), 14);

    let reader = reader.sharing_rows(store.clone(), "source".into());
    assert_eq!(read(&reader, &lists).await, (listed_rows.clone(), all));
    for (changed, expected) in [
        ("Pod", vec!["pods"]),
        ("ReplicaSet", vec!["pods", "replicasets"]),
        ("Service", vec!["pods", "services"]),
        ("Secret", vec!["pods", "secrets"]),
    ] {
        let kind: WatchResourceKind = serde_json::from_value(json!({ "kind": changed })).unwrap();
        store.mark_watch_resource_dirty("source", "dev", &kind, Some("apps"));
        let (rows, lists) = read(&reader, &lists).await;
        assert_eq!(rows, listed_rows, "{changed}");
        assert_eq!(lists, expected, "{changed}");
    }
}
