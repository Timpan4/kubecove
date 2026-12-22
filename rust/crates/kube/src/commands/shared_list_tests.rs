use super::*;
use crate::commands::{ClusterAccess, ClusterLiveStore, FixedClusterAccess};
use crate::models::{AppError, AppErrorKind, WatchResourceKey, WatchResourceKind};
use futures_util::{FutureExt, future::join_all};
use http::{Response, StatusCode};
use k8s_openapi::api::core::v1::Pod;
use kube::{Client, ResourceExt, client::Body};
use serde::Deserialize;
use std::time::Duration;

type Change<'a> = Box<dyn Fn(&ClusterLiveStore, &str) + 'a>;
type Requests = tower_test::mock::Handle<http::Request<Body>, Response<Body>>;

#[derive(Clone, Deserialize)]
struct Name {
    metadata: kube::api::ObjectMeta,
}

fn cluster() -> (ClusterAccess, Requests) {
    let (service, requests) = tower_test::mock::pair::<http::Request<Body>, Response<Body>>();
    let access = FixedClusterAccess::new(Client::new(service, "default")).access();
    (access, requests)
}

fn pods(names: &[&str]) -> Response<Body> {
    let items: Vec<_> = names
        .iter()
        .map(|name| serde_json::json!({"metadata": {"name": name, "namespace": "apps"}}))
        .collect();
    let list = serde_json::json!({
        "apiVersion": "v1", "kind": "PodList",
        "metadata": {"resourceVersion": "7"}, "items": items
    });
    Response::new(Body::from(serde_json::to_vec(&list).unwrap()))
}

async fn read(client: &ListClient, params: &ListParams) -> Result<Vec<String>, AppError> {
    let api: Api<Pod> = Api::all(client.client().clone());
    let list = client.list_objects(&api, params).await?;
    assert_eq!(list.metadata.resource_version.as_deref(), Some("7"));
    Ok(list.items.iter().map(ResourceExt::name_any).collect())
}

async fn no_request(requests: &mut Requests) {
    let next = tokio::time::timeout(Duration::from_millis(20), requests.next_request()).await;
    assert!(next.is_err(), "unexpected request");
}

#[tokio::test]
async fn readers_of_one_list_share_its_download_and_decode_their_own_rows() {
    let (access, mut requests) = cluster();
    let store = ClusterLiveStore::default();
    // Every command resolves its own access.
    let table = access
        .clone()
        .sharing_lists(&store)
        .list_client("dev")
        .await;
    let map = access.sharing_lists(&store).list_client("dev").await;
    let (table, map) = (table.unwrap(), map.unwrap());
    let params = ListParams::default();
    let api: Api<Pod> = Api::all(table.client().clone());
    let serve = async {
        let (_, send) = requests.next_request().await.unwrap();
        send.send_response(pods(&["api", "web"]));
        no_request(&mut requests).await;
    };
    let (names, objects, ()) = tokio::join!(
        table.list::<_, Name>(&api, &params),
        read(&map, &params),
        serve
    );
    let names: Vec<_> = names
        .unwrap()
        .items
        .into_iter()
        .map(|row| row.metadata.name.unwrap())
        .collect();
    assert_eq!(names, ["api", "web"]);
    assert_eq!(objects.unwrap(), ["api", "web"]);
}

#[tokio::test]
async fn a_finished_download_is_not_reused_or_kept() {
    let (access, mut requests) = cluster();
    let store = ClusterLiveStore::default();
    let client = access
        .sharing_lists(&store)
        .list_client("dev")
        .await
        .unwrap();
    for name in ["old", "new"] {
        let serve = async {
            let (_, send) = requests.next_request().await.unwrap();
            send.send_response(pods(&[name]));
        };
        let params = ListParams::default();
        let (rows, ()) = tokio::join!(read(&client, &params), serve);
        assert_eq!(rows.unwrap(), [name]);
        assert_eq!(store.list_reads().running(), 0);
    }
}

#[tokio::test]
async fn a_reader_after_a_refresh_watch_event_or_close_starts_its_own_download() {
    let pod = WatchResourceKind {
        kind: "Pod".into(),
        group: None,
        version: None,
        api_version: None,
        plural: None,
        namespaced: Some(true),
    };
    let key = WatchResourceKey {
        resource_kind: pod.clone(),
        namespace: None,
    };
    let changes: [(&str, Change<'_>); 4] = [
        (
            "refresh view",
            Box::new(|store, source| {
                store.refresh_view(source, "dev", std::slice::from_ref(&key), &[]);
            }),
        ),
        (
            "refresh kind",
            Box::new(|store, source| {
                store.refresh_resources(source, "dev", std::slice::from_ref(&key));
            }),
        ),
        (
            "watch event",
            Box::new(|store, source| {
                store.mark_watch_resource_dirty(source, "dev", &pod, Some("apps"));
            }),
        ),
        (
            "workspace closed",
            Box::new(|store, _| {
                store.cancel_loading();
            }),
        ),
    ];
    for (name, change) in changes {
        let (access, mut requests) = cluster();
        let store = ClusterLiveStore::default();
        let source = access.source_key().to_owned();
        let client = access
            .sharing_lists(&store)
            .list_client("dev")
            .await
            .unwrap();
        let params = ListParams::default();
        let mut before = Box::pin(read(&client, &params));
        assert!(before.as_mut().now_or_never().is_none());
        let (_, old) = requests.next_request().await.unwrap();

        change(&store, &source);
        let mut after = Box::pin(read(&client, &params));
        assert!(after.as_mut().now_or_never().is_none());
        let (_, new) = tokio::time::timeout(Duration::from_secs(1), requests.next_request())
            .await
            .unwrap_or_else(|_| panic!("{name} joined the older download"))
            .unwrap();
        // The earlier reader keeps the download it started with.
        new.send_response(pods(&["new"]));
        old.send_response(pods(&["old"]));
        assert_eq!(after.await.unwrap(), ["new"], "{name}");
        assert_eq!(before.await.unwrap(), ["old"], "{name}");
    }
}

#[tokio::test]
async fn changes_in_another_context_leave_a_download_shared() {
    let (access, mut requests) = cluster();
    let store = ClusterLiveStore::default();
    let source = access.source_key().to_owned();
    let client = access
        .sharing_lists(&store)
        .list_client("dev")
        .await
        .unwrap();
    let params = ListParams::default();
    let mut first = Box::pin(read(&client, &params));
    assert!(first.as_mut().now_or_never().is_none());
    store.refresh_view(&source, "de", &[], &[]);
    store.refresh_view(&source, "prod", &[], &[]);
    let serve = async {
        let (_, send) = requests.next_request().await.unwrap();
        send.send_response(pods(&["api"]));
        no_request(&mut requests).await;
    };
    let (first, second, ()) = tokio::join!(first, read(&client, &params), serve);
    assert_eq!(first.unwrap(), second.unwrap());
}

#[tokio::test]
async fn different_lists_are_not_shared() {
    let (access, mut requests) = cluster();
    let store = ClusterLiveStore::default();
    let access = access.sharing_lists(&store);
    let dev = access.list_client("dev").await.unwrap();
    let prod = access.list_client("prod").await.unwrap();
    let other_store = access
        .clone()
        .sharing_lists(&ClusterLiveStore::default())
        .list_client("dev")
        .await
        .unwrap();
    let all = ListParams::default();
    let labelled = ListParams::default().labels("app=api");
    let one = ListParams::default().limit(1);
    let apps: Api<Pod> = Api::namespaced(dev.client().clone(), "apps");
    let everywhere: Api<Pod> = Api::all(dev.client().clone());
    let reads = vec![
        read(&dev, &all).map(drop).boxed_local(),
        read(&dev, &labelled).map(drop).boxed_local(),
        read(&dev, &one).map(drop).boxed_local(),
        read(&prod, &all).map(drop).boxed_local(),
        read(&other_store, &all).map(drop).boxed_local(),
        dev.list_objects(&apps, &all).map(drop).boxed_local(),
        dev.list_metadata(&everywhere, &all).map(drop).boxed_local(),
    ];
    let expected = reads.len();
    let serve = async {
        let mut responses = Vec::new();
        for _ in 0..expected {
            responses.push(requests.next_request().await.unwrap().1);
        }
        no_request(&mut requests).await;
        for send in responses {
            send.send_response(pods(&[]));
        }
    };
    tokio::join!(join_all(reads), serve);
}

#[tokio::test]
async fn a_download_outlives_its_first_reader_but_not_its_last() {
    let (access, mut requests) = cluster();
    let store = ClusterLiveStore::default();
    let client = access
        .sharing_lists(&store)
        .list_client("dev")
        .await
        .unwrap();
    let params = ListParams::default();
    let mut first = Box::pin(read(&client, &params));
    let mut second = Box::pin(read(&client, &params));
    assert!(first.as_mut().now_or_never().is_none());
    assert!(second.as_mut().now_or_never().is_none());
    drop(first);
    let (_, send) = requests.next_request().await.unwrap();
    // The first reader polled the request, so the answer must wake the second.
    let (rows, ()) = tokio::join!(second, async {
        tokio::task::yield_now().await;
        send.send_response(pods(&["api"]));
    });
    assert_eq!(rows.unwrap(), ["api"]);

    let mut abandoned = Box::pin(read(&client, &params));
    assert!(abandoned.as_mut().now_or_never().is_none());
    drop(abandoned);
    assert_eq!(store.list_reads().running(), 0);
}

#[tokio::test]
async fn every_reader_gets_the_error_with_its_kind_and_text() {
    let (access, mut requests) = cluster();
    let store = ClusterLiveStore::default();
    let alone = access.list_client("dev").await.unwrap();
    let shared = access
        .sharing_lists(&store)
        .list_client("dev")
        .await
        .unwrap();
    let params = ListParams::default();
    let forbidden = || {
        let status = serde_json::json!({
            "apiVersion": "v1", "kind": "Status", "status": "Failure",
            "message": "pods is forbidden", "reason": "Forbidden", "code": 403
        });
        Response::builder()
            .status(StatusCode::FORBIDDEN)
            .body(Body::from(serde_json::to_vec(&status).unwrap()))
            .unwrap()
    };
    let serve = async {
        for _ in 0..2 {
            let (_, send) = requests.next_request().await.unwrap();
            send.send_response(forbidden());
        }
    };
    let (alone, first, second, ()) = tokio::join!(
        read(&alone, &params),
        read(&shared, &params),
        read(&shared, &params),
        serve
    );
    let alone = alone.unwrap_err();
    assert_eq!(alone.kind, AppErrorKind::Forbidden);
    for error in [first.unwrap_err(), second.unwrap_err()] {
        assert_eq!(error.kind, alone.kind);
        assert_eq!(error.message, alone.message);
    }
}
