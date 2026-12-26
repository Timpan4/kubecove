use super::super::overlay_motion::Shown;
use super::{Filter, Inspector};
use crate::{targets::TestSupportExt, theme::Tokens, ui};
use gpui_kit::component::input::Input;
use gpui_kit::{
    AnyElement, Context, Div, Hsla, MouseButton, Role, SharedString, Window, div, prelude::*, px,
    rgb,
};

const PREVIEW_KEY: &str = if cfg!(target_os = "macos") {
    "⌥ P"
} else {
    "Alt + P"
};

pub(super) fn blue() -> Hsla {
    rgb(crate::design::tokens::PALETTE_ACCENT).into()
}
pub(super) fn dim() -> Hsla {
    rgb(crate::design::tokens::PALETTE_MUTED).into()
}
fn key(label: &'static str) -> Div {
    ui::text(label, crate::design::tokens::LABEL, 18.)
        .text_color(rgb(crate::design::tokens::PALETTE_KEY))
        .px(px(5.))
        .rounded(px(5.))
        .border_1()
        .border_color(Tokens::border())
        .bg(gpui_kit::white().opacity(0.04))
}

impl Inspector {
    pub(in crate::inspector) fn palette_overlay(
        &mut self,
        shown: Shown,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let compact = window.viewport_size().width <= px(600.);
        let preview = self.palette.preview && self.palette.active.is_some();
        let body = div()
            .flex()
            .min_h_0()
            .flex_1()
            .when(compact, |d| d.flex_col())
            .child(self.palette_list(compact, cx))
            .when_some(self.palette.active.filter(|_| preview), |d, pos| {
                d.child(self.preview_pane(pos, compact, cx))
            });
        let dialog = div()
            .id("palette-dialog")
            .test_support()
            .role(Role::Dialog)
            .aria_label("Search")
            .flex()
            .flex_col()
            .w_full()
            .max_w(px(if preview { 776. } else { 616. }))
            .h(px(518.))
            .max_h_full()
            .overflow_hidden()
            .rounded(px(15.))
            .border_1()
            .border_color(Tokens::input())
            .bg(rgb(crate::design::tokens::PALETTE_PANEL))
            .text_color(rgb(crate::design::tokens::PALETTE_TEXT))
            .shadow_2xl()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .capture_key_down(cx.listener(Self::palette_key))
            .child(self.palette_input(compact, preview, cx))
            .child(self.palette_tabs(compact, cx))
            .child(body)
            .child(self.palette_footer(compact));
        shown
            .surface(
                div()
                    .id("palette")
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .p(px(12.))
                    .bg(gpui_kit::black().opacity(0.8))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| this.close_palette(window, cx)),
                    )
                    .child(dialog),
            )
            .into_any_element()
    }

    fn palette_input(&self, compact: bool, preview: bool, cx: &mut Context<Self>) -> Div {
        let label = if preview { "Hide preview" } else { "Preview" };
        let enabled = self.palette.active.is_some();
        let toggle = div()
            .id("palette-preview-toggle")
            .test_support()
            .role(Role::Button)
            .aria_label(label)
            .aria_expanded(preview)
            .flex()
            .flex_none()
            .items_center()
            .gap(px(7.))
            .px(px(7.))
            .h(px(30.))
            .rounded(px(6.))
            .border_1()
            .border_color(Tokens::border())
            .when(preview, |d| {
                d.bg(rgb(crate::design::tokens::PALETTE_SELECTION))
                    .border_color(rgb(crate::design::tokens::PALETTE_FOCUS))
                    .text_color(blue())
            })
            .when(!enabled, |d| {
                d.opacity(0.5)
                    .aria_description("Disabled until a result is available")
            })
            .when(enabled, |d| {
                d.cursor_pointer()
                    .hover(|d| d.bg(rgb(crate::design::tokens::PALETTE_HIGHLIGHT)))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.toggle_palette_preview(cx);
                        this.palette
                            .query
                            .update(cx, |input, cx| input.focus(window, cx));
                    }))
            })
            .child(ui::icon(
                if preview {
                    "panel-right-close"
                } else {
                    "panel-right-open"
                },
                15.,
                blue(),
            ))
            .when(!compact, |d| {
                d.child(ui::medium(ui::xs(label))).child(shortcut())
            });
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(10.))
            .h(px(52.))
            .pt(px(5.))
            .px(px(17.))
            .child(ui::icon("search", 20., blue()))
            .child(
                Input::new(&self.palette.query)
                    .id("palette-query")
                    .aria_label("Search views, namespaces, resources, and actions")
                    .appearance(false)
                    .flex_1()
                    .min_w_0(),
            )
            .when(!self.palette.query.read(cx).value().is_empty(), |d| {
                d.child(
                    div()
                        .id("palette-clear")
                        .test_support()
                        .role(Role::Button)
                        .aria_label("Clear search")
                        .p(px(4.))
                        .cursor_pointer()
                        .child(ui::icon("x", 16., dim()))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.palette.query.update(cx, |input, cx| {
                                input.set_value("", window, cx);
                                input.focus(window, cx);
                            })
                        })),
                )
            })
            .child(toggle)
            .child(
                key("Esc")
                    .id("palette-dismiss")
                    .test_support()
                    .role(Role::Button)
                    .aria_label("Close command palette")
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, window, cx| this.close_palette(window, cx))),
            )
    }

    fn palette_tabs(&self, compact: bool, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_none()
            .h(px(43.))
            .px(px(if compact { 4. } else { 12. }))
            .border_b_1()
            .border_color(Tokens::border())
            .children(Filter::ORDER.map(|filter| {
                let active = self.palette.filter == filter;
                div()
                    .id(SharedString::from(format!(
                        "palette-filter:{}",
                        filter.label()
                    )))
                    .test_support()
                    .role(Role::Button)
                    .aria_label(filter.label())
                    .aria_description("Use Alt+Up or Alt+Down to change filters")
                    .aria_selected(active)
                    .flex()
                    .items_center()
                    .justify_center()
                    .px(px(if compact { 5. } else { 12. }))
                    .h_full()
                    .cursor_pointer()
                    .text_color(dim())
                    .hover(|d| d.text_color(Tokens::foreground()))
                    .when(active, |d| {
                        d.border_b_2().border_color(blue()).text_color(blue())
                    })
                    .child(ui::medium(ui::xs(filter.label())))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if this.palette.filter != filter {
                            this.palette.filter = filter;
                            this.refresh_palette(cx);
                        }
                        this.palette
                            .query
                            .update(cx, |input, cx| input.focus(window, cx));
                    }))
            }))
    }

    fn palette_footer(&self, compact: bool) -> Div {
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(7.))
            .px(px(17.))
            .h(px(43.))
            .border_t_1()
            .border_color(Tokens::border())
            .bg(gpui_kit::black().opacity(0.12))
            .text_color(dim())
            .child(ui::icon("network", 15., blue()))
            .child(
                ui::xs(self.scope.context.clone())
                    .min_w_0()
                    .flex_1()
                    .truncate(),
            )
            .when(!compact, |d| {
                d.child(key("↑"))
                    .child(key("↓"))
                    .child(ui::xs("Navigate").mr(px(8.)))
            })
            .when(compact, |d| d.child(shortcut()).child(ui::xs("Preview")))
            .child(key("↵"))
            .child(ui::xs("Open"))
    }
}

fn shortcut() -> impl IntoElement {
    key(PREVIEW_KEY)
        .id("palette-preview-shortcut")
        .test_support()
        .aria_label(PREVIEW_KEY)
}
