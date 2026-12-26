//! The dialog that saves, opens, renames and deletes named views, as
//! `NamedViewsDialog.svelte` lays it out. Every control takes focus, so each
//! action works from the keyboard.

use super::{EditMode, Inspector};
use crate::design::tokens;
use crate::focus_reveal::RevealFocusExt as _;
use crate::inspector::controls::{Variant, button};
use crate::inspector::surface::small_button;
use crate::targets::{ObservedElement, TestSupportExt};
use crate::theme::Tokens;
use crate::ui;
use crate::workspaces::named_views::NamedView;
use gpui_kit::component::input::Input;
use gpui_kit::{
    AnyElement, ClickEvent, Context, Div, KeyDownEvent, MouseButton, Role, SharedString, Stateful,
    Window, base::FocusTrapElement, div, prelude::*, px, relative,
};

fn error_line(id: &'static str, message: &str) -> impl IntoElement {
    ui::xs(message.to_owned())
        .text_color(Tokens::destructive())
        .id(id)
        .test_support()
        .role(Role::Alert)
        .aria_label(message.to_owned())
}

/// A text input that fills its row.
fn input_slot(input: impl IntoElement) -> Div {
    div().flex_1().min_w_0().child(input)
}

impl Inspector {
    /// A dialog button. GPUI turns Enter and Space on it into its click.
    fn named_view_action(
        &self,
        id: impl Into<SharedString>,
        label: impl Into<SharedString>,
        variant: Variant,
        enabled: bool,
        cx: &mut Context<Self>,
    ) -> ObservedElement<Stateful<Div>> {
        let id = id.into();
        let focus = self.named_view_button(&id, cx);
        button(variant, tokens::CONTROL, !enabled)
            .id(id)
            .test_support()
            .role(Role::Button)
            .aria_label(label.into())
            .when(enabled, |button| button.track_focus(&focus))
            .focus_visible(|style| style.border_color(Tokens::ring()))
    }

    /// The Resources toolbar's button for the dialog.
    pub(in crate::inspector) fn named_views_button(
        &self,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        small_button(Some("bookmark"), "Views")
            .h(px(tokens::CONTROL))
            .id("panel-control:Named views")
            .test_support()
            .role(Role::Button)
            .aria_label("Named views")
            .track_focus(&self.named_views.trigger_focus)
            .focus_visible(|style| style.border_color(Tokens::ring()))
            .cursor_pointer()
            .on_click(cx.listener(|this, _, window, cx| this.show_named_views(window, cx)))
    }

    pub(in crate::inspector) fn named_views_dialog(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let state = &self.named_views;
        if !state.open {
            return None;
        }
        let dialog_focus = state.dialog_focus.clone();
        let (views, unsupported) = self.named_view_list();
        let list = if views.is_empty() {
            ui::muted(ui::xs("No saved views in this workspace."))
                .id("named-views-empty")
                .test_support()
                .aria_label("No saved views in this workspace.")
                .into_any_element()
        } else {
            div()
                .flex()
                .flex_col()
                .rounded(px(8.))
                .border_1()
                .border_color(Tokens::border())
                .id("named-views-list")
                .test_support()
                .role(Role::List)
                .aria_label("Saved views")
                .children(views.iter().enumerate().map(|(index, view)| {
                    div()
                        .flex()
                        .items_center()
                        .gap(px(tokens::SPACE))
                        .min_w_0()
                        .p(px(8.))
                        .when(index > 0, |row| {
                            row.border_t_1().border_color(Tokens::border())
                        })
                        .child(self.named_view_row(view, cx))
                }))
                .into_any_element()
        };
        let kept = (unsupported > 0).then(|| {
            let text = if unsupported == 1 {
                "1 saved view uses an unsupported format and is kept.".to_owned()
            } else {
                format!("{unsupported} saved views use an unsupported format and are kept.")
            };
            ui::muted(ui::xs(text.clone()))
                .id("named-views-unsupported")
                .test_support()
                .aria_label(text)
        });
        let dialog = ui::card()
            .bg(Tokens::surface2())
            .id("named-views-dialog")
            .test_support()
            .role(Role::Dialog)
            .aria_label("Named views")
            .track_focus(&dialog_focus)
            .w_full()
            .max_w(px(tokens::DIALOG_WIDTH))
            .max_h(relative(0.9))
            .p(px(tokens::PANEL_INSET))
            .gap(px(tokens::PANEL_INSET))
            .flex()
            .flex_col()
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key != "escape" {
                    return;
                }
                if this.named_views.editing.is_some() {
                    this.cancel_named_view_edit(window, cx);
                } else {
                    this.close_named_views(window, cx);
                }
                cx.stop_propagation();
            }))
            .on_mouse_down_out(cx.listener(|this, _, window, cx| {
                this.close_named_views(window, cx);
            }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(ui::heading("Named views", 14., 20.))
                    .child(ui::muted(ui::xs(
                        "A view keeps the search, filters, kinds, sort, contexts and namespaces. Opening one reads the cluster again.",
                    ))),
            )
            .child(self.named_view_save_form(cx))
            .child(
                div()
                    .id("named-views-scroll")
                    .flex()
                    .flex_col()
                    .gap(px(tokens::SPACE))
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(list)
                    .children(kept).reveal_focus(),
            )
            .child(
                div().flex().justify_end().child(
                    self.named_view_action(
                        "named-views-close",
                        "Close",
                        Variant::Outline,
                        true,
                        cx,
                    )
                    .child("Close")
                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.close_named_views(window, cx);
                    })),
                ),
            );
        Some(
            div()
                .id("named-views-overlay")
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .p(px(12.))
                .bg(gpui_kit::black().opacity(0.5))
                .occlude()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(dialog)
                .focus_trap("named-views-trap", &dialog_focus)
                .into_any_element(),
        )
    }

    fn named_view_save_form(&self, cx: &mut Context<Self>) -> Div {
        let state = &self.named_views;
        let current = self.current_question(cx);
        let enabled = current.is_ok();
        let help = current.map_or_else(str::to_owned, |question| question.summary());
        let help = match &state.save_error {
            Some(error) => error_line("named-view-save-error", error).into_any_element(),
            None => ui::muted(ui::xs(help.clone()))
                .id("named-view-current")
                .test_support()
                .aria_label(help)
                .into_any_element(),
        };
        div()
            .flex()
            .flex_col()
            .gap(px(tokens::SPACE))
            .children(
                state
                    .open_error
                    .as_ref()
                    .map(|error| error_line("named-view-open-error", error)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(tokens::SPACE))
                    .child(input_slot(
                        Input::new(&state.name)
                            .id("named-view-name")
                            .aria_label("View name")
                            .h(px(tokens::CONTROL))
                            .text_xs()
                            .disabled(!enabled),
                    ))
                    .child(
                        self.named_view_action(
                            "named-view-save",
                            "Save current view",
                            Variant::Default,
                            enabled,
                            cx,
                        )
                        .child("Save current view")
                        .when(enabled, |button| {
                            button.on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                this.save_named_view(window, cx);
                            }))
                        }),
                    ),
            )
            .child(help)
            .children(state.status.as_ref().map(|status| {
                ui::muted(ui::xs(status.clone()))
                    .id("named-view-status")
                    .test_support()
                    .role(Role::Status)
                    .aria_label(status.clone())
            }))
    }

    fn named_view_row(&self, view: &NamedView, cx: &mut Context<Self>) -> Div {
        let editing = self
            .named_views
            .editing
            .as_ref()
            .filter(|editing| editing.id == view.id);
        let row = div()
            .flex()
            .flex_1()
            .flex_wrap()
            .items_center()
            .gap(px(tokens::SPACE))
            .min_w_0();
        let Some(editing) = editing else {
            return row.children(self.named_view_controls(view, cx));
        };
        let (content, confirm) = match editing.mode {
            EditMode::Rename => (
                input_slot(
                    Input::new(&self.named_views.rename)
                        .id("named-view-rename")
                        .aria_label(format!("New name for {}", view.name))
                        .h(px(tokens::CONTROL))
                        .text_xs(),
                ),
                self.named_view_action(
                    "named-view-rename-save",
                    "Save name",
                    Variant::Default,
                    true,
                    cx,
                )
                .child("Save name")
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.rename_named_view(window, cx);
                })),
            ),
            EditMode::Delete => (
                div()
                    .flex_1()
                    .min_w_0()
                    .child(ui::xs(format!("Delete view \"{}\"?", view.name)).truncate()),
                self.named_view_action(
                    "named-view-delete-confirm",
                    "Delete view",
                    Variant::Destructive,
                    true,
                    cx,
                )
                .child("Delete view")
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.delete_named_view(window, cx);
                })),
            ),
        };
        row.child(content)
            .child(confirm)
            .child(
                self.named_view_action(
                    "named-view-edit-cancel",
                    "Cancel",
                    Variant::Outline,
                    true,
                    cx,
                )
                .child("Cancel")
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.cancel_named_view_edit(window, cx);
                })),
            )
            .children(editing.error.as_ref().map(|error| {
                div()
                    .w_full()
                    .child(error_line("named-view-edit-error", error))
            }))
    }

    fn named_view_controls(&self, view: &NamedView, cx: &mut Context<Self>) -> [AnyElement; 3] {
        let summary = view.question.summary();
        let id = format!("named-view-open:{}", view.id);
        let focus = self.named_view_button(&id, cx);
        let target = view.clone();
        let open = div()
            .id(SharedString::from(id))
            .test_support()
            .role(Role::Button)
            .aria_label(format!("Open view {}", view.name))
            .aria_description(summary.clone())
            .track_focus(&focus)
            .flex()
            .flex_1()
            .items_center()
            .gap(px(tokens::SPACE))
            .min_w_0()
            .px(px(8.))
            .py(px(4.))
            .rounded(px(8.))
            .border_1()
            .border_color(gpui_kit::transparent_black())
            .focus_visible(|style| style.border_color(Tokens::ring()))
            .hover(|style| style.bg(Tokens::muted()))
            .cursor_pointer()
            .child(ui::icon("bookmark", 14., Tokens::muted_foreground()))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .child(ui::medium(ui::xs(view.name.clone())).truncate())
                    .child(ui::muted(ui::xs(summary)).truncate()),
            )
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.open_named_view(target.clone(), window, cx);
            }));
        let mut edit = |label: &'static str, id: &str, mode: EditMode| {
            let target = view.clone();
            self.named_view_action(
                format!("named-view-{id}:{}", view.id),
                format!("{label} view {}", view.name),
                Variant::Ghost,
                true,
                cx,
            )
            .child(label)
            .on_click(
                cx.listener(move |this, _: &ClickEvent, window: &mut Window, cx| {
                    this.edit_named_view(&target, mode, window, cx);
                }),
            )
            .into_any_element()
        };
        [
            open.into_any_element(),
            edit("Rename", "rename", EditMode::Rename),
            edit("Delete", "delete", EditMode::Delete),
        ]
    }
}
