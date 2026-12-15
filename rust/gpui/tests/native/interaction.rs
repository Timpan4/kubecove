use gpui_kit::test::TestWindowExt;
use gpui_kit::{AnyWindowHandle, AppContext, TestAppContext};
use std::time::Duration;

pub(super) fn click(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &'static str) {
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click(id, cx);
    })
    .unwrap();
    cx.run_until_parked();
}

pub(super) fn advance_ms(cx: &mut TestAppContext, millis: u64) {
    advance_duration(cx, Duration::from_millis(millis));
}

pub(super) fn advance_duration(cx: &mut TestAppContext, by: Duration) {
    cx.background_executor.advance_clock(by);
    cx.run_until_parked();
}
