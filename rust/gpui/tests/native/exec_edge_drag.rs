//! Selection drags against the bottom of the docked terminal, where the window ends just below the
//! rows. The parity driver drags past the window, which a maximized window does not allow.
use super::Controlled;
use super::session_controls::pod;
use gpui_kit::test::TestWindowExt;
use gpui_kit::{
    AnyWindowHandle, AppContext, ClipboardItem, InputEvent, Modifiers, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Point, TestAppContext, point, px, size,
};
use std::{sync::Arc, time::Duration};

/// The dock takes 40% of the window, so these heights leave strips of 0 to 13 px below the last row.
fn windows() -> impl Iterator<Item = u16> {
    (900..936).step_by(3)
}

fn terminal(cx: &mut TestAppContext) -> AnyWindowHandle {
    let backend = Arc::new(Controlled::default());
    let lines: Vec<_> = (0..200).map(|line| format!("line {line}")).collect();
    *backend.sessions.exec_output.lock().unwrap() = Some(lines.join("\r\n"));
    pod(cx, backend)
}

fn settle(cx: &mut TestAppContext, handle: AnyWindowHandle) {
    for _ in 0..2 {
        cx.update_window(handle, |_, w, cx| w.render_frame(cx))
            .unwrap();
        cx.run_until_parked();
    }
}

fn shown(cx: &mut TestAppContext, handle: AnyWindowHandle) -> Vec<String> {
    cx.update_window(handle, |_, w, cx| {
        w.render_frame(cx);
        let terminal = w.find("exec-terminal");
        let label = terminal.label().unwrap_or_default();
        label
            .lines()
            .map(|line| line.trim_end().to_owned())
            .collect()
    })
    .unwrap()
}

/// Scrolls up to line 0, then returns its row, its first cell and the window's last pixel below it.
fn scroll_up(
    cx: &mut TestAppContext,
    handle: AnyWindowHandle,
) -> (usize, Point<Pixels>, Point<Pixels>) {
    cx.update_window(handle, |_, w, cx| {
        w.scroll(
            "exec-terminal",
            gpui_kit::ScrollDelta::Pixels(point(px(0.), px(14. * 500.))),
            cx,
        );
    })
    .unwrap();
    let row = shown(cx, handle)
        .iter()
        .position(|line| line == "line 0")
        .expect("the first line shows after scrolling up");
    cx.update_window(handle, |_, w, _| {
        let origin = w.find("exec-terminal").bounds().origin;
        let from = origin + point(px(10.5), px(8. + (row as f32 + 0.5) * 14.));
        (row, from, point(from.x, w.viewport_size().height - px(1.)))
    })
    .unwrap()
}

fn drag(cx: &mut TestAppContext, handle: AnyWindowHandle, from: Point<Pixels>, to: Point<Pixels>) {
    let modifiers = Modifiers::default();
    cx.update_window(handle, |_, w, cx| {
        let down = MouseDownEvent {
            button: MouseButton::Left,
            position: from,
            modifiers,
            click_count: 1,
            first_mouse: false,
        };
        w.dispatch_event(down.to_platform_input(), cx);
        w.render_frame(cx);
        for position in [from + point(px(0.), px(-14.)), to] {
            let motion = MouseMoveEvent {
                position,
                pressed_button: Some(MouseButton::Left),
                modifiers,
            };
            w.dispatch_event(motion.to_platform_input(), cx);
            w.render_frame(cx);
        }
    })
    .unwrap();
}

fn hold(cx: &mut TestAppContext, ms: u64) {
    for _ in 0..ms / 50 {
        cx.background_executor
            .advance_clock(Duration::from_millis(50));
        cx.run_until_parked();
    }
}

/// Releases the button at `at` and returns the copied selection.
fn release_and_copy(cx: &mut TestAppContext, handle: AnyWindowHandle, at: Point<Pixels>) -> String {
    cx.update_window(handle, |_, w, cx| {
        let up = MouseUpEvent {
            button: MouseButton::Left,
            position: at,
            modifiers: Modifiers::default(),
            click_count: 1,
        };
        w.dispatch_event(up.to_platform_input(), cx);
        w.render_frame(cx);
        cx.write_to_clipboard(ClipboardItem::new_string(String::new()));
        let copy = if cfg!(target_os = "macos") {
            "cmd-c"
        } else {
            "ctrl-insert"
        };
        w.press(copy, cx);
        cx.read_from_clipboard()
            .and_then(|item| item.text())
            .unwrap_or_default()
    })
    .unwrap()
}

// Failure mode: the last pixels of the window scroll one row at a time, or not at all when the
// rows end flush with it. A faster scroll skips or repeats lines in the copied text.
#[gpui_kit::test]
fn a_drag_held_at_the_windows_bottom_selects_every_line(cx: &mut TestAppContext) {
    let handle = terminal(cx);
    let expected: Vec<_> = (0..200).map(|line| format!("line {line}")).collect();
    for height in windows() {
        cx.simulate_window_resize(handle, size(px(1440.), px(f32::from(height))));
        settle(cx, handle);
        let (_, from, bottom) = scroll_up(cx, handle);
        drag(cx, handle, from, bottom);
        hold(cx, 1500);
        assert_eq!(
            release_and_copy(cx, handle, bottom),
            expected.join("\n"),
            "window height {height}"
        );
    }
}

// Failure mode: a drag that only passes the bottom edge, or runs along the last row, moves the
// view the reader is selecting from.
#[gpui_kit::test]
fn a_short_drag_or_a_drag_along_the_last_row_does_not_scroll(cx: &mut TestAppContext) {
    let handle = terminal(cx);
    for height in windows() {
        cx.simulate_window_resize(handle, size(px(1440.), px(f32::from(height))));
        settle(cx, handle);
        let (_, from, bottom) = scroll_up(cx, handle);
        let before = shown(cx, handle);
        drag(cx, handle, from, bottom);
        hold(cx, 150);
        release_and_copy(cx, handle, bottom);
        assert_eq!(shown(cx, handle), before, "window height {height}");

        let last = cx
            .update_window(handle, |_, w, _| {
                let bounds = w.find("exec-terminal").bounds();
                let rows = ((f32::from(bounds.size.height) - 8.) / 14.).floor();
                bounds.origin.y + px(8. + rows * 14. - 0.5)
            })
            .unwrap();
        let modifiers = Modifiers::default();
        cx.update_window(handle, |_, w, cx| {
            let position = point(from.x, last);
            let down = MouseDownEvent {
                button: MouseButton::Left,
                position,
                modifiers,
                click_count: 1,
                first_mouse: false,
            };
            w.dispatch_event(down.to_platform_input(), cx);
            w.render_frame(cx);
            let motion = MouseMoveEvent {
                position: position + point(px(100.), px(0.)),
                pressed_button: Some(MouseButton::Left),
                modifiers,
            };
            w.dispatch_event(motion.to_platform_input(), cx);
            w.render_frame(cx);
        })
        .unwrap();
        hold(cx, 1500);
        release_and_copy(cx, handle, point(from.x + px(100.), last));
        assert_eq!(shown(cx, handle), before, "window height {height}");
    }
}

// Failure mode: the scroll timer outlives the button and moves the view after the release.
#[gpui_kit::test]
fn releasing_the_button_stops_the_scroll(cx: &mut TestAppContext) {
    let handle = terminal(cx);
    cx.simulate_window_resize(handle, size(px(1440.), px(900.)));
    settle(cx, handle);
    let (_, from, bottom) = scroll_up(cx, handle);
    let start = shown(cx, handle);
    drag(cx, handle, from, bottom);
    hold(cx, 400);
    release_and_copy(cx, handle, bottom);
    let released = shown(cx, handle);
    assert_ne!(released, start, "the drag scrolled");
    assert_ne!(released.last().map(String::as_str), Some("line 199"));
    hold(cx, 1500);
    assert_eq!(shown(cx, handle), released);
}
