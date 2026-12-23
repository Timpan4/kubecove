//! Failure modes of keyboard focus while sidebar branches close, which the web
//! has no counterpart for, because its closed rows leave the document:
//! - a row or search input keeps focus after its branch closed, so keys go
//!   nowhere and Tab starts over from the top of the window;
//! - the input drawn while the Custom Resources section folds is not where or
//!   as large as the real one, so it jumps as the fold ends.
use super::{Controlled, interaction::click, open};
use gpui_kit::test::{TestEventExt, TestQueryExt, TestWindowExt};
use gpui_kit::{
    AnyWindowHandle, AppContext, InputEvent, MouseDownEvent, MouseUpEvent, TestAppContext,
};
use kubecove_gpui::control_motion::DURATION;
use std::sync::Arc;

const SEARCH: &str = "custom-resource-search";

fn focused(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &'static str) -> bool {
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.find(id).focused() == Some(true)
    })
    .unwrap()
}

/// Presses the mouse on `control`, tabs to `target` and only then lets go. The
/// press moves focus to the control's row, so this puts focus on a row that the
/// click hides, as an assistive tool's click, which moves no focus, also does.
fn click_with_focus_on(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
    control: &'static str,
    target: &'static str,
) {
    let button = gpui_kit::MouseButton::Left;
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        let position = window.find(control).bounds().center();
        let down = MouseDownEvent {
            button,
            position,
            modifiers: Default::default(),
            click_count: 1,
            first_mouse: false,
        };
        window.dispatch_event(down.to_platform_input(), cx);
        window.render_frame(cx);
        let stops = window.elements().len();
        for _ in 0..stops {
            if window.find(target).focused() == Some(true) {
                break;
            }
            window.press("tab", cx);
            window.render_frame(cx);
        }
        assert_eq!(window.find(target).focused(), Some(true));
        // A key press hides the pointer until it moves again.
        window.pointer_move(position, Some(button), cx);
        let up = MouseUpEvent {
            button,
            position,
            modifiers: Default::default(),
            click_count: 1,
        };
        window.dispatch_event(up.to_platform_input(), cx);
    })
    .unwrap();
    cx.run_until_parked();
}

fn settle(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    cx.background_executor.advance_clock(DURATION);
    cx.update_window(handle, |_, window, cx| window.render_frame(cx))
        .unwrap();
}

#[gpui_kit::test]
fn a_closing_branch_hands_focus_to_its_row(cx: &mut TestAppContext) {
    for control in ["tree-toggle:Workloads", "collapse-sidebar"] {
        let handle = open(cx, Arc::new(Controlled::default()));
        click(cx, handle, "tree-toggle:Workloads");
        settle(cx, handle);
        click_with_focus_on(cx, handle, control, "tree:Workloads/Pod");
        assert!(focused(cx, handle, "nav:Workloads"), "{control}");
    }
}

#[gpui_kit::test]
fn a_closing_custom_section_hands_focus_to_its_row(cx: &mut TestAppContext) {
    for control in ["nav-toggle:Custom Resources", "collapse-sidebar"] {
        let handle = open(cx, Arc::new(Controlled::default()));
        click(cx, handle, "nav-toggle:Custom Resources");
        settle(cx, handle);
        click_with_focus_on(cx, handle, control, SEARCH);
        assert!(focused(cx, handle, "nav:Custom Resources"), "{control}");
    }
}

#[gpui_kit::test]
fn the_folding_search_input_matches_the_settled_one(cx: &mut TestAppContext) {
    let handle = open(cx, Arc::new(Controlled::default()));
    let bounds = |cx: &mut TestAppContext| {
        cx.update_window(handle, |_, window, cx| {
            window.render_frame(cx);
            let (row, search) = (window.find("nav:Custom Resources"), window.find(SEARCH));
            (
                search.bounds().size,
                search.bounds().origin - row.bounds().origin,
            )
        })
        .unwrap()
    };
    click(cx, handle, "nav-toggle:Custom Resources");
    cx.background_executor.advance_clock(DURATION / 2);
    let folding = bounds(cx);
    settle(cx, handle);
    assert_eq!(folding, bounds(cx));
}
