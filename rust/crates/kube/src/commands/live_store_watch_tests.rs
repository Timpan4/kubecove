use super::*;
use crate::models::AppError;
use serde_json::json;

const SOURCE: &str = "source";
const CONTEXT: &str = "dev";

fn summary(name: &str, namespace: &str, status: &str) -> ResourceSummary {
    serde_json::from_value(json!({
        "kind": "Pod", "cluster": CONTEXT, "name": name, "namespace": namespace,
        "age": "1m", "status": status
    }))
    .unwrap()
}

/// A typed projection that reads the phase as the status. Pods named
/// "opaque" have no projection.
fn project(_kind: &str, _context: &str, object: &DynamicObject) -> Option<ResourceSummary> {
    let name = object.metadata.name.as_deref()?;
    (name != "opaque").then(|| {
        summary(
            name,
            object.metadata.namespace.as_deref().unwrap_or_default(),
            object.data["status"]["phase"].as_str().unwrap_or_default(),
        )
    })
}

fn pod(name: &str, phase: &str, version: &str) -> DynamicObject {
    serde_json::from_value(json!({
        "apiVersion": "v1", "kind": "Pod",
        "metadata": {"name": name, "namespace": "apps", "resourceVersion": version},
        "status": {"phase": phase}
    }))
    .unwrap()
}

fn pods() -> WatchResourceKind {
    WatchResourceKind {
        kind: "Pod".into(),
        group: Some(String::new()),
        version: Some("v1".into()),
        api_version: Some("v1".into()),
        plural: Some("pods".into()),
        namespaced: Some(true),
    }
}

/// A watch of `namespace` (`None` for all) that has delivered every change
/// after `position`.
fn origin<'a>(namespace: Option<&'a str>, position: Option<&'a str>) -> WatchOrigin<'a> {
    WatchOrigin {
        namespace,
        position,
    }
}

/// Reads the pods of `namespace`, listing `loaded` at version "10" on a miss.
async fn list(
    store: &ClusterLiveStore,
    namespace: Option<&str>,
    loaded: Vec<ResourceSummary>,
) -> ListSnapshot {
    store
        .typed_resources(
            SOURCE.into(),
            CONTEXT.into(),
            "Pod".into(),
            namespace.map(str::to_owned),
            move || async move {
                Ok::<_, AppError>(super::super::ListedResources {
                    rows: loaded,
                    resource_version: Some("10".into()),
                    printer: None,
                })
            },
        )
        .await
        .unwrap()
}

fn statuses(snapshot: &ListSnapshot) -> Vec<(String, String)> {
    snapshot
        .rows
        .iter()
        .map(|row| (row.name.clone(), row.status.clone().unwrap_or_default()))
        .collect()
}

// Failure modes: a modified object leaves its cached row stale or lists the
// kind again; an added object is missing; a deleted object lingers; an event
// after a delete updates the wrong row; the namespace list and the
// all-namespace list disagree; the list version stays behind the applied event.
#[tokio::test]
async fn watch_events_update_cached_lists_without_listing_again() {
    // A namespace read uses a cached all-namespace list, so each list gets its own store.
    for namespace in [None, Some("apps")] {
        let store = ClusterLiveStore::default().applying_watch_rows(project);
        let seed = vec![
            summary("a", "apps", "Pending"),
            summary("b", "apps", "Running"),
        ];
        let held = list(&store, namespace, seed).await;
        // Each event's watch position is the previous event's version.
        for (event, position) in [
            (WatchEvent::Modified(pod("a", "Running", "11")), "10"),
            (WatchEvent::Added(pod("c", "Pending", "12")), "11"),
            (WatchEvent::Deleted(pod("b", "Running", "13")), "12"),
            (WatchEvent::Modified(pod("c", "Failed", "14")), "13"),
        ] {
            store.apply_watch_event(
                SOURCE,
                CONTEXT,
                &pods(),
                origin(namespace, Some(position)),
                &event,
            );
        }
        let snapshot = list(&store, namespace, Vec::new()).await;
        assert_eq!(
            statuses(&snapshot),
            [
                ("a".into(), "Running".into()),
                ("c".into(), "Failed".into())
            ],
            "{namespace:?}"
        );
        assert_eq!(snapshot.resource_version.as_deref(), Some("14"));
        assert_eq!(
            statuses(&held),
            [
                ("a".into(), "Pending".into()),
                ("b".into(), "Running".into())
            ]
        );
        assert_eq!(held.resource_version.as_deref(), Some("10"));
    }
}

// Failure modes: a second watch of the same list that runs behind the first
// (or a list read after an event) rolls a row back, brings back a deleted
// object, or moves the list version backwards.
#[tokio::test]
async fn events_the_list_already_holds_are_skipped() {
    let store = ClusterLiveStore::default().applying_watch_rows(project);
    let seed = vec![
        summary("a", "apps", "Pending"),
        summary("b", "apps", "Running"),
    ];
    list(&store, None, seed).await;
    for (event, position) in [
        (WatchEvent::Modified(pod("b", "Failed", "11")), "10"),
        (WatchEvent::Deleted(pod("b", "Failed", "12")), "11"),
        (WatchEvent::Modified(pod("a", "Running", "13")), "12"),
        // The lagging watch, and an event older than the list.
        (WatchEvent::Modified(pod("b", "Failed", "11")), "10"),
        (WatchEvent::Modified(pod("a", "Pending", "9")), "8"),
    ] {
        store.apply_watch_event(
            SOURCE,
            CONTEXT,
            &pods(),
            origin(None, Some(position)),
            &event,
        );
    }
    let snapshot = list(&store, None, Vec::new()).await;
    assert_eq!(statuses(&snapshot), [("a".into(), "Running".into())]);
    assert_eq!(snapshot.resource_version.as_deref(), Some("13"));
}

// A competing watch can publish a different snapshot while a reader forces
// copy-on-write. Relist if the winner still needs this event, and keep a newer
// winner clean if it already includes the event.
#[tokio::test]
async fn watch_copy_losing_to_a_concurrent_update_relists_only_if_needed() {
    for (competing_version, expected) in [("11", "Relisted"), ("13", "Competing")] {
        let store = ClusterLiveStore::default().applying_watch_rows(project);
        let held = list(&store, None, vec![summary("a", "apps", "Pending")]).await;
        let key = resource_cache_key(
            SOURCE,
            CONTEXT,
            &typed_kind_key("Pod"),
            &ScopeNamespace::All,
        );
        let change = WatchChange {
            namespace: Some("apps"),
            name: "a",
            version: Some("12"),
            event_number: Some(12),
            position: Some(10),
        };
        store.resources.patch_ready_with(
            &key,
            true,
            &change,
            &Projection::Row(Some(summary("a", "apps", "Copied")), None),
            |edit, rows, row| {
                let copied = edit.copied_rows(rows, row);
                std::thread::scope(|scope| {
                    scope
                        .spawn(|| {
                            store.apply_watch_event(
                                SOURCE,
                                CONTEXT,
                                &pods(),
                                origin(None, Some("10")),
                                &WatchEvent::Modified(pod("a", "Competing", competing_version)),
                            );
                        })
                        .join()
                        .unwrap();
                });
                copied
            },
        );
        let snapshot = list(&store, None, vec![summary("a", "apps", "Relisted")]).await;
        assert_eq!(statuses(&snapshot), [("a".into(), expected.into())]);
        assert_eq!(held.resource_version.as_deref(), Some("10"));
    }
}

// Failure modes: a namespace watch advances the all-namespace list past
// changes in other namespaces; a watch that started after the list (or replays
// from "0") patches it across changes it never delivered. Each must make the
// next read list again.
#[tokio::test]
async fn events_that_do_not_follow_the_list_make_the_next_read_list_again() {
    let relisted = vec![summary("fresh", "apps", "Running")];
    for (list_namespace, watch) in [
        (None, origin(Some("apps"), Some("10"))),
        (Some("apps"), origin(None, Some("15"))),
        (Some("apps"), origin(None, None)),
    ] {
        let store = ClusterLiveStore::default().applying_watch_rows(project);
        list(
            &store,
            list_namespace,
            vec![summary("a", "apps", "Pending")],
        )
        .await;
        store.apply_watch_event(
            SOURCE,
            CONTEXT,
            &pods(),
            watch,
            &WatchEvent::Modified(pod("a", "Running", "16")),
        );
        let snapshot = list(&store, list_namespace, relisted.clone()).await;
        assert_eq!(
            statuses(&snapshot),
            [("fresh".into(), "Running".into())],
            "{list_namespace:?} {watch:?}"
        );
    }
}

// Failure modes: an event the store cannot project, or one that arrives while
// a list is in flight, is lost instead of forcing the next read to list again;
// a store built without watch rows (the web's) stops listing again.
#[tokio::test]
async fn unappliable_watch_events_make_the_next_read_list_again() {
    let relisted = vec![summary("fresh", "apps", "Running")];
    for store in [
        ClusterLiveStore::default(),
        ClusterLiveStore::default().applying_watch_rows(project),
    ] {
        list(&store, None, vec![summary("a", "apps", "Pending")]).await;
        store.apply_watch_event(
            SOURCE,
            CONTEXT,
            &pods(),
            origin(None, Some("10")),
            &WatchEvent::Modified(pod("opaque", "Running", "11")),
        );
        let snapshot = list(&store, None, relisted.clone()).await;
        assert_eq!(statuses(&snapshot), [("fresh".into(), "Running".into())]);
    }

    let store = ClusterLiveStore::default().applying_watch_rows(project);
    let (release, wait) = tokio::sync::oneshot::channel::<()>();
    let loading = store.clone();
    let in_flight = tokio::spawn(async move {
        loading
            .typed_resources(
                SOURCE.into(),
                CONTEXT.into(),
                "Pod".into(),
                None,
                move || async move {
                    wait.await.unwrap();
                    Ok::<_, AppError>(vec![summary("a", "apps", "Pending")])
                },
            )
            .await
            .unwrap()
    });
    tokio::task::yield_now().await;
    store.apply_watch_event(
        SOURCE,
        CONTEXT,
        &pods(),
        origin(None, Some("10")),
        &WatchEvent::Modified(pod("a", "Running", "11")),
    );
    release.send(()).unwrap();
    in_flight.await.unwrap();
    let snapshot = list(&store, None, relisted).await;
    assert_eq!(statuses(&snapshot), [("fresh".into(), "Running".into())]);
}

/// A read that starts while a change is recorded must not join a download from
/// before it: the read would replace the list the change just marked dirty, and
/// keep the older rows as current. Holding the cache lock stops the change where
/// it reaches the cached lists.
#[cfg(feature = "test-support")]
#[tokio::test]
async fn a_change_detaches_running_downloads_before_it_reaches_the_cached_lists() {
    use crate::commands::FixedClusterAccess;
    use futures_util::FutureExt;
    use kube::{Api, Client, api::ListParams, client::Body};
    use std::time::{Duration, Instant};

    for (name, store) in [
        (
            "projected",
            ClusterLiveStore::default().applying_watch_rows(project),
        ),
        ("marked dirty", ClusterLiveStore::default()),
    ] {
        let (service, _requests) =
            tower_test::mock::pair::<http::Request<Body>, http::Response<Body>>();
        let access = FixedClusterAccess::new(Client::new(service, "default")).access();
        let source = access.source_key().to_owned();
        let client = access
            .sharing_lists(&store)
            .list_client(CONTEXT)
            .await
            .unwrap();

        let pod_api: Api<k8s_openapi::api::core::v1::Pod> = Api::all(client.client().clone());
        let params = ListParams::default();
        let mut read = std::pin::pin!(client.list_objects(&pod_api, &params));
        assert!(read.as_mut().now_or_never().is_none());
        assert_eq!(store.list_reads().running(), 1);

        std::thread::scope(|scope| {
            let cached_lists = store.resources.entries.lock().unwrap();
            scope.spawn(|| {
                let event = WatchEvent::Modified(pod("api", "Running", "11"));
                store.apply_watch_event(&source, CONTEXT, &pods(), origin(None, None), &event);
            });

            let deadline = Instant::now() + Duration::from_secs(1);
            while store.list_reads().running() > 0 && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(1));
            }
            let running = store.list_reads().running();
            drop(cached_lists);

            assert_eq!(
                running, 0,
                "{name}: a later read could join the older download"
            );
        });
    }
}

mod declared_columns {
    use super::*;

    const SCOPES: [Option<&str>; 2] = [Some("apps"), None];

    fn definitions(path: &str) -> Arc<PrinterDefinitions> {
        let crd = json!({"spec": {"versions": [{"name": "v1", "additionalPrinterColumns": [
            {"name": "Size", "type": "integer", "jsonPath": path}
        ]}]}});
        let definitions = PrinterDefinitions::from_crd(&crd.to_string(), "v1").unwrap();
        Arc::new(definitions.unwrap())
    }

    fn widgets() -> WatchResourceKind {
        WatchResourceKind {
            kind: "Widget".into(),
            group: Some("example.com".into()),
            version: Some("v1".into()),
            api_version: Some("example.com/v1".into()),
            plural: Some("widgets".into()),
            namespaced: Some(true),
        }
    }

    async fn list(
        store: &ClusterLiveStore,
        namespace: Option<&str>,
        printer: Option<Arc<PrinterDefinitions>>,
    ) -> ListSnapshot {
        let kind = discovered(&widgets()).unwrap();
        store
            .dynamic_resources(
                SOURCE.into(),
                CONTEXT.into(),
                kind,
                namespace.map(str::to_owned),
                move || async move {
                    Ok::<_, AppError>(super::super::super::ListedResources {
                        rows: Vec::new(),
                        resource_version: Some("10".into()),
                        printer,
                    })
                },
            )
            .await
            .unwrap()
    }

    fn sizes(snapshot: &ListSnapshot) -> Vec<Option<String>> {
        let size = |row: &ResourceSummary| {
            let printer = row.printer.as_ref()?;
            Some(printer.cells[0].as_ref()?.text.clone())
        };
        snapshot.rows.iter().map(size).collect()
    }

    // Failure modes: a watched row loses its declared cells; two cached scopes read
    // with different definitions of one version share a row, so one of them shows
    // a value from the other's path.
    #[tokio::test]
    async fn a_watched_row_reads_the_columns_of_the_list_it_joins() {
        let added = WatchEvent::Added(
            serde_json::from_value(json!({
                "apiVersion": "example.com/v1", "kind": "Widget",
                "metadata": {"name": "a", "namespace": "apps", "resourceVersion": "11"},
                "spec": {"size": 3, "limit": 9}
            }))
            .unwrap(),
        );
        for (all_path, all_sizes) in [(".spec.size", 1), (".spec.limit", 0)] {
            let store = ClusterLiveStore::default().applying_watch_rows(project);
            for (scope, path) in SCOPES.into_iter().zip([".spec.size", all_path]) {
                list(&store, scope, Some(definitions(path))).await;
            }
            store.apply_watch_event(
                SOURCE,
                CONTEXT,
                &widgets(),
                origin(None, Some("10")),
                &added,
            );

            // A list the row could not join is dirty, so this read loads the empty one.
            let all = list(&store, None, None).await;
            assert_eq!(sizes(&all).len(), all_sizes, "{all_path}");
            if all_sizes == 1 {
                assert_eq!(sizes(&all), [Some("3".to_owned())]);
            }
        }
    }
}
