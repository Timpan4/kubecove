//! Failure modes, written before the code:
//! 1. A change to one kind lists the other kinds of the map again.
//! 2. A changed kind keeps its old rows, also when the change arrives while
//!    the kind is being listed.
//! 3. A change to a custom kind is taken for the built-in kind of that name.
//! 4. A built-in change probes every custom kind for presence again.
//! 5. A new or removed definition keeps the old set of custom kinds.
//! 6. A manual refresh is served from kept rows.
use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

const CONTEXT: &str = "dev";

fn watched(api_version: Option<&str>, kind: &str) -> WatchResourceKind {
    WatchResourceKind {
        kind: kind.into(),
        group: None,
        version: None,
        api_version: api_version.map(Into::into),
        plural: None,
        namespaced: Some(true),
    }
}

fn custom(api_version: &str, kind: &str) -> DiscoveredResourceKind {
    DiscoveredResourceKind {
        group: "example.com".into(),
        version: "v1".into(),
        api_version: api_version.into(),
        plural: "services".into(),
        kind: kind.into(),
        namespaced: true,
        short_names: Vec::new(),
    }
}

/// Counts the lists of each kind a map needs, as `[Deployment, Service, custom Service, presence]`.
#[derive(Default)]
struct Map {
    store: ClusterLiveStore,
    lists: [Arc<AtomicUsize>; 4],
}

impl Map {
    async fn read(&self) -> [usize; 4] {
        let count = |index: usize| {
            let lists = Arc::clone(&self.lists[index]);
            move || async move {
                lists.fetch_add(1, Ordering::Relaxed);
                Ok(())
            }
        };
        for (index, kind) in ["Deployment", "Service"].into_iter().enumerate() {
            self.store
                .builtin_map_rows("source", CONTEXT, &[], kind, count(index))
                .await
                .unwrap();
        }
        let kind = custom("example.com/v1", "Service");
        self.store
            .custom_map_rows("source", CONTEXT, &[], &kind, count(2))
            .await
            .unwrap();
        let presence = count(3);
        self.store
            .present_custom_resource_kinds("source".into(), CONTEXT.into(), vec![], || async {
                presence().await.map(|()| Vec::new())
            })
            .await
            .unwrap();
        [0, 1, 2, 3].map(|index| self.lists[index].load(Ordering::Relaxed))
    }

    fn change(&self, kind: &WatchResourceKind) {
        self.store
            .mark_watch_resource_dirty("source", CONTEXT, kind, Some("apps"));
    }
}

#[tokio::test]
async fn a_change_lists_only_its_own_kind_again() {
    let map = Map::default();
    assert_eq!(map.read().await, [1, 1, 1, 1]);
    map.change(&watched(None, "Pod"));
    assert_eq!(map.read().await, [1, 1, 1, 1]);
    map.change(&watched(None, "Deployment"));
    assert_eq!(map.read().await, [2, 1, 1, 1]);
    map.change(&watched(Some("v1"), "Service"));
    assert_eq!(map.read().await, [2, 2, 1, 1]);
    map.change(&watched(Some("example.com/v1"), "Service"));
    assert_eq!(map.read().await, [2, 2, 2, 2]);
    map.change(&watched(None, "CustomResourceDefinition"));
    assert_eq!(map.read().await, [2, 2, 2, 3]);
    map.store.refresh_view("source", CONTEXT, &[], &[]);
    assert_eq!(map.read().await, [3, 3, 3, 4]);
}

#[tokio::test]
async fn a_change_during_a_list_is_not_hidden_by_it() {
    let store = ClusterLiveStore::default();
    let changing = store.clone();
    let rows = store
        .builtin_map_rows("source", CONTEXT, &[], "Deployment", || async move {
            let kind = watched(None, "Deployment");
            changing.mark_watch_resource_dirty("source", CONTEXT, &kind, None);
            Ok("before")
        })
        .await
        .unwrap();
    assert_eq!(*rows, "before");
    let rows = store
        .builtin_map_rows("source", CONTEXT, &[], "Deployment", || async {
            Ok("after")
        })
        .await
        .unwrap();
    assert_eq!(*rows, "after");
}
