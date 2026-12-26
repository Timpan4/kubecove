//! A failure mode of the Wave 3 pages that the shared scenario cannot see:
//! - Tab passes over the header action of a new page.
use super::super::{Controlled, open};
use gpui_kit::test::TestWindowExt;
use gpui_kit::{AnyWindowHandle, App, AppContext, TestAppContext, Window};
use std::sync::Arc;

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
