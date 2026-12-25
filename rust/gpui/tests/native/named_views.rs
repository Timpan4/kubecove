//! Named views whose kinds are read late, twice or not at all.

use super::interaction::click;
use super::*;
use gpui_kit::AnyWindowHandle;
use kubecove_gpui::backend::{CLUSTER_KINDS, Listed};
use kubecove_lib::models::{DiscoveredResourceKind, WatchResourceKey, WatchResourceKind};

#[derive(Default)]
pub(super) struct ViewControls {
    /// The custom kinds every context serves.
    pub kinds: Mutex<Vec<DiscoveredResourceKind>>,
    /// Holds the next discovery of kinds.
    held: Mutex<Option<tokio::sync::oneshot::Receiver<()>>>,
    pub nodes_denied: AtomicBool,
    /// The context and kind of each list of one kind.
    pub kind_reads: Mutex<Vec<(String, String)>>,
}

impl ViewControls {
    pub fn kinds(&self) -> Read<Vec<DiscoveredResourceKind>> {
        let kinds = self.kinds.lock().unwrap().clone();
        let held = self.held.lock().unwrap().take();
        Box::pin(async move {
            if let Some(held) = held {
                let _ = held.await;
            }
            Ok(kinds)
        })
    }

    pub fn denied_nodes(&self, context: &str) -> Option<Read<ScopeResult>> {
        let mut listed = cluster_lists(context);
        listed.retain(|list| list.key.resource_kind.kind != "Node");
        self.nodes_denied.load(Ordering::SeqCst).then(|| {
            Box::pin(async move {
                Ok(ScopeResult {
                    warnings: vec!["Node: nodes is forbidden".into()],
                    listed,
                    ..ScopeResult::default()
                })
            }) as Read<ScopeResult>
        })
    }
}

/// Every list of a complete cluster read.
pub(super) fn cluster_lists(context: &str) -> Vec<Listed> {
    CLUSTER_KINDS
        .iter()
        .map(|kind| Listed {
            context: context.to_owned(),
            key: WatchResourceKey {
                resource_kind: WatchResourceKind {
                    kind: (*kind).to_owned(),
                    group: None,
                    version: None,
                    api_version: None,
                    plural: None,
                    namespaced: Some(false),
                },
                namespace: None,
            },
        })
        .collect()
}

/// Opens the saved view "Nodes" of a workspace with `contexts`.
fn open_node_view(
    cx: &mut TestAppContext,
    backend: Arc<Controlled>,
    contexts: &[&str],
) -> AnyWindowHandle {
    backend.workspace.enabled.store(true, Ordering::SeqCst);
    {
        let mut document = backend.argo.document.lock().unwrap();
        document.workspaces = vec![kubecove_gpui::workspaces::SavedWorkspace {
            id: 1,
            name: "Parity mock workspace".into(),
            context: "mock-dev".into(),
            group: contexts.iter().map(|&context| context.into()).collect(),
            group_name: None,
            namespaces: vec![],
            kinds: vec![],
            updated: 1,
            reviews: vec![],
        }];
        let view = json!({
            "id": "nodes", "name": "Nodes", "search": "", "kinds": ["Node"],
            "sort": { "column": "name", "desc": false }, "health": "all", "gitOpsOwner": null,
            "contexts": contexts, "allNamespaces": true, "namespaces": [],
        });
        let mut twin = view.clone();
        twin["name"] = json!("Twin");
        document.named_views.insert(1, vec![view, twin]);
    }
    let handle = open(cx, backend);
    click(cx, handle, "panel-control:Named views");
    click(cx, handle, "named-view-open:nodes");
    handle
}

fn has(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &'static str) -> bool {
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.try_find(id).is_some()
    })
    .unwrap()
}

/// Failure mode: the view lists its Nodes a second time in the context that the
/// cluster read covers, and the two answers replace each other's rows. Here the
/// second list would be empty, as a partial one can be.
#[gpui_kit::test]
fn a_view_lists_the_cluster_kinds_of_the_selected_context_once(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    let handle = open_node_view(cx, backend.clone(), &["mock-dev", "mock-other"]);
    assert_eq!(
        *backend.views.kind_reads.lock().unwrap(),
        [("mock-other".to_owned(), "Node".to_owned())]
    );
    assert!(has(cx, handle, "resource:Node::dev-control-plane:mock-dev"));
}

/// Failure mode: Nodes that the cluster read could not list are missing from
/// the view, and its status says that everything is live.
#[gpui_kit::test]
fn a_view_reports_the_cluster_kinds_that_were_not_listed(cx: &mut TestAppContext) {
    let status = |cx: &mut TestAppContext, denied: bool, contexts: &[&str]| {
        let backend = Arc::new(Controlled::default());
        backend.views.nodes_denied.store(denied, Ordering::SeqCst);
        let handle = open_node_view(cx, backend, contexts);
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.find("live-label").label().map(str::to_owned)
        })
        .unwrap()
    };
    for contexts in [&["mock-dev", "mock-other"][..], &["mock-dev"]] {
        assert_eq!(status(cx, false, contexts).as_deref(), Some("Live"));
        assert_ne!(status(cx, true, contexts).as_deref(), Some("Live"));
    }
}

/// Failure mode: a view saved while the clusters' kinds are discovered again
/// loses the custom kind that the picker still has selected.
#[gpui_kit::test]
fn a_view_saved_during_discovery_keeps_its_custom_kinds(cx: &mut TestAppContext) {
    let widget = json!({
        "group": "example.test", "version": "v1", "apiVersion": "example.test/v1",
        "kind": "Widget", "plural": "widgets", "namespaced": true, "shortNames": [],
    });
    let backend = Arc::new(Controlled::default());
    *backend.views.kinds.lock().unwrap() = vec![serde_json::from_value(widget).unwrap()];
    let handle = open(cx, backend.clone());
    click(cx, handle, "kinds-picker");
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("kind-search", cx);
        window.input("Widget", cx);
    })
    .unwrap();
    click(cx, handle, "pick-kind:example.test/v1/widgets/Widget");
    let (_hold, held) = tokio::sync::oneshot::channel();
    *backend.views.held.lock().unwrap() = Some(held);
    click(cx, handle, "namespace:payments");
    assert!(
        backend.views.held.lock().unwrap().is_none(),
        "the kinds are discovered again"
    );
    click(cx, handle, "panel-control:Named views");
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("named-view-name", cx);
        window.input("Widgets", cx);
        window.press("enter", cx);
    })
    .unwrap();
    cx.run_until_parked();
    let document = backend.argo.document.lock().unwrap();
    let saved = document.named_views.values().next().expect("a saved view");
    let kinds = saved[0]["kinds"].as_array().unwrap();
    assert!(
        kinds.iter().any(|kind| kind["kind"] == "Widget"),
        "{kinds:?}"
    );
}

/// Failure mode: after the opened view is deleted, another stored entry with
/// its ID takes its place in the list, and renaming that one renames the
/// question that is still open.
#[gpui_kit::test]
fn renaming_a_twin_of_a_deleted_view_leaves_the_opened_one(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    let handle = open_node_view(cx, backend.clone(), &["mock-dev", "mock-other"]);
    let notice = |cx: &mut TestAppContext| {
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            window.find("named-view-notice").label().map(str::to_owned)
        })
        .unwrap()
    };
    assert_eq!(notice(cx).as_deref(), Some("Opened from view \"Nodes\""));
    click(cx, handle, "panel-control:Named views");
    click(cx, handle, "named-view-delete:nodes");
    click(cx, handle, "named-view-delete-confirm");
    click(cx, handle, "named-view-rename:nodes");
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.press("secondary-a", cx);
        window.input("Renamed twin", cx);
        window.press("enter", cx);
    })
    .unwrap();
    let stored = backend.argo.document.lock().unwrap().named_views[&1].clone();
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0]["name"], "Renamed twin");
    assert_eq!(notice(cx).as_deref(), Some("Opened from view \"Nodes\""));
}
