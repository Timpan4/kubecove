//! Failure modes of the Wave 3 pages that the shared scenario cannot see:
//! - Tab passes over the header action of a new page;
//! - the Helm row, or "Back to Helm", leaves the install task open;
//! - an install task left open shows again when Helm opens from another page.
use super::super::{Controlled, open};
use gpui_kit::test::TestWindowExt;
use gpui_kit::{AnyWindowHandle, App, AppContext, TestAppContext, Window};
use std::sync::Arc;

const INSTALL: &str = "helm-install-chart";

fn step<R>(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    act: impl FnOnce(&mut Window, &mut App) -> R,
) -> R {
    let result = cx
        .update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            act(window, cx)
        })
        .unwrap();
    cx.run_until_parked();
    result
}

/// Reaches `id` with Tab and presses Enter.
fn press(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &'static str) {
    // More presses than any of these pages has stops.
    for _ in 0..250 {
        let reached = step(cx, handle, |window, cx| {
            window.press("tab", cx);
            window.render_frame(cx);
            kubecove_gpui::focused_control(window, cx)
                .is_some_and(|focused| focused == gpui_kit::ElementId::from(id))
        });
        if reached {
            step(cx, handle, |window, cx| window.press("enter", cx));
            return;
        }
    }
    panic!("Tab never reached {id}");
}

fn installing(cx: &mut TestAppContext, handle: AnyWindowHandle) -> bool {
    step(cx, handle, |window, _| {
        let installing = window
            .try_find("area-title")
            .is_some_and(|title| title.label() == Some("Install chart"));
        assert_ne!(installing, window.try_find(INSTALL).is_some());
        installing
    })
}

#[gpui_kit::test]
fn every_way_to_helm_closes_the_install_task(cx: &mut TestAppContext) {
    let handle = open(cx, Arc::new(Controlled::default()));
    step(cx, handle, |window, cx| window.click("nav:Helm", cx));
    assert!(!installing(cx, handle));

    press(cx, handle, INSTALL);
    assert!(installing(cx, handle));
    press(cx, handle, "area-back");
    assert!(!installing(cx, handle), "Back to Helm");

    press(cx, handle, INSTALL);
    step(cx, handle, |window, cx| window.click("nav:Helm", cx));
    assert!(!installing(cx, handle), "the Helm row");

    press(cx, handle, INSTALL);
    step(cx, handle, |window, cx| window.click("nav:Fleet", cx));
    step(cx, handle, |window, cx| window.click("nav:Helm", cx));
    assert!(!installing(cx, handle), "Helm from another page");
}

#[gpui_kit::test]
fn back_to_gitops_works_with_the_keyboard(cx: &mut TestAppContext) {
    let handle = open(cx, Arc::new(Controlled::default()));
    step(cx, handle, |window, cx| {
        window.click("nav-toggle:GitOps", cx)
    });
    for area in ["nav:Definitions", "nav:Administration"] {
        // The branch unfolds over a few frames.
        cx.background_executor
            .advance_clock(std::time::Duration::from_secs(1));
        step(cx, handle, |window, cx| window.click(area, cx));
        assert!(step(cx, handle, |window, _| window
            .try_find("area-title")
            .is_some()));
        press(cx, handle, "area-back");
        step(cx, handle, |window, _| {
            assert!(window.try_find("area-title").is_none(), "{area}");
            assert_eq!(window.find("nav:GitOps").selected(), Some(true));
        });
    }
}
