//! Failure modes of the Events page that the browser mocks cannot hold open.
use super::*;
use gpui_kit::test::TestQueryExt;
use kubecove_lib::models::{WorkspaceEvent, WorkspaceEvents};

pub fn target(name: &str) -> ResourceSummary {
    serde_json::from_value(json!({
        "kind": "Deployment", "apiVersion": "apps/v1", "cluster": "mock-dev", "name": name,
        "namespace": "payments", "age": "1d", "uid": format!("{name}-uid"),
    }))
    .unwrap()
}

pub fn read() -> Read<WorkspaceEvents> {
    let items = ["payments-api", "payments-worker"].map(|name| {
        let target = target(name);
        WorkspaceEvent {
            event: ResourceEventSummary {
                event_type: "Normal".into(),
                reason: "Scaled".into(),
                message: "Scaled up".into(),
                count: 1,
                last_seen: "1m".into(),
                last_seen_at: None,
                source: "test".into(),
                namespace: target.namespace.clone(),
            },
            cluster: target.cluster.clone(),
            api_version: target.api_version.clone(),
            kind: Some(target.kind.clone()),
            namespace: target.namespace.clone(),
            name: Some(target.name.clone()),
            uid: target.uid.clone(),
        }
    });
    Box::pin(async move {
        Ok(WorkspaceEvents {
            items: items.into(),
            partial: false,
        })
    })
}

fn step(
    cx: &mut TestAppContext,
    handle: gpui_kit::AnyWindowHandle,
    act: impl FnOnce(&mut gpui_kit::Window, &mut gpui_kit::App),
) {
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        act(window, cx);
    })
    .unwrap();
    cx.run_until_parked();
}

/// Failure mode: a target read that finishes after the open detail gained a
/// draft replaces that detail and loses the draft.
#[gpui_kit::test]
fn a_late_event_target_keeps_a_draft_started_during_its_read(cx: &mut TestAppContext) {
    const DRAFT: &str = "kind: Deployment\nmetadata:\n  name: edited-during-read\n";
    let backend = Arc::new(Controlled::default());
    let handle = open(cx, backend.clone());
    step(cx, handle, |window, cx| {
        window.click("view-all-namespaces", cx)
    });
    step(cx, handle, |window, cx| {
        window.click("workspace-events:Cluster Events", cx)
    });
    step(cx, handle, |window, cx| {
        window.click("workspace-event-open:0", cx)
    });
    step(cx, handle, |window, cx| window.click("show-yaml", cx));
    step(cx, handle, |window, cx| window.click("edit-draft", cx));

    let (release, gate) = tokio::sync::oneshot::channel();
    *backend.detail.details_gate.lock().unwrap() = Some(gate);
    step(cx, handle, |window, cx| {
        window.click("workspace-event-open:1", cx)
    });
    assert!(
        backend.detail.details_gate.lock().unwrap().is_none(),
        "the second target read did not start"
    );
    step(cx, handle, |window, cx| {
        detail_tabs::edit_draft(window, cx, DRAFT)
    });
    release.send(()).expect("the target read was cancelled");
    cx.run_until_parked();
    step(cx, handle, |window, _| {
        assert_eq!(window.find_by_label("Resource YAML").value(), Some(DRAFT));
    });
}
