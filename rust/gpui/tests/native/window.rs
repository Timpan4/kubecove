//! Opens the client on the controlled backend and drives its shell.
use super::*;

pub(super) fn open(cx: &mut TestAppContext, backend: Arc<Controlled>) -> gpui_kit::AnyWindowHandle {
    cx.update(gpui_kit::init);
    let opening = cx.update(|cx| {
        gpui_kit::open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds {
                    origin: Default::default(),
                    // The web driver's viewport.
                    size: size(px(1440.), px(900.)),
                })),
                focus: false,
                show: false,
                ..Default::default()
            },
            cx,
            move |window, cx| {
                cx.new(|cx| {
                    Inspector::new(backend, window, cx).with_saved_workspace(
                        "Parity mock workspace",
                        "mock-dev",
                        cx,
                    )
                })
            },
        )
    });
    cx.run_until_parked();
    let (window, _) = futures::FutureExt::now_or_never(opening)
        .expect("window opened")
        .unwrap();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click("open-resources", cx);
    })
    .unwrap();
    cx.run_until_parked();
    window
}

/// Refresh lives in the Live updates menu, as in the web top bar. The menu
/// stays open after a refresh, so this closes it again.
pub(super) fn refresh(cx: &mut TestAppContext, handle: gpui_kit::AnyWindowHandle) {
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        window.click("live-status", cx);
        window.render_frame(cx);
        window.click("refresh", cx);
        window.render_frame(cx);
        window.click("live-status", cx);
    })
    .unwrap();
}
