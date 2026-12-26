use gpui_kit::{
    AnyWindowHandle, Bounds, HeadlessAppContext, Window, WindowBounds, WindowOptions, div,
    prelude::*, px, size,
};
use kubecove_gpui::{
    design::{self, State},
    theme::{SANS, Tokens},
};

struct Gallery;

impl Render for Gallery {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .p(px(32.))
            .bg(Tokens::background())
            .text_color(Tokens::foreground())
            .font_family(SANS)
            .text_size(px(13.))
            .line_height(px(18.))
            .flex()
            .flex_col()
            .gap(px(16.))
            .child("Resource health")
            .children(
                [
                    (
                        State::Warning,
                        "Needs attention",
                        "payments-api-7d9c9b7f8d-k2r9p",
                    ),
                    (State::Healthy, "Healthy", "payments-api-7d9c9b7f8d-x4m8v"),
                    (State::Danger, "Degraded", "payments-ingress"),
                    (State::Unknown, "Unknown", "payments-secret"),
                    (State::Unknown, "Not evaluated", "payments-config"),
                    (State::Pending, "Loading", "payments-worker"),
                ]
                .into_iter()
                .map(|(state, label, name)| {
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(div().w(px(260.)).child(name))
                        .child(design::indicator(state, label))
                        .when(matches!(state, State::Warning), |row| {
                            row.child(design::partial())
                                .child(design::restart_count("2", false))
                        })
                }),
            )
    }
}

pub(super) fn open(cx: &mut HeadlessAppContext) -> AnyWindowHandle {
    let opening = cx.update(|cx| {
        gpui_kit::open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds {
                    origin: Default::default(),
                    size: size(px(1440.), px(900.)),
                })),
                focus: false,
                show: false,
                ..Default::default()
            },
            cx,
            |_, cx| cx.new(|_| Gallery),
        )
    });
    cx.run_until_parked();
    futures::FutureExt::now_or_never(opening)
        .expect("gallery opened")
        .unwrap()
        .0
}
