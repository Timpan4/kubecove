//! The dialogs of the Fleet page: the labels of one context, and the consent to read TLS Secrets.

use super::model::{label, plural};
use super::parts;
use crate::inspector::Inspector;
use crate::inspector::controls::{Variant, button};
use crate::preferences::ContextLabels;
use crate::targets::{ObservedElement, TestSupportExt};
use crate::theme::Tokens;
use crate::ui;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::{
    AnyElement, AppContext, Context, Div, Entity, FocusHandle, Focusable, KeyDownEvent,
    MouseButton, Role, Stateful, Subscription, Window, base::FocusTrapElement, div, prelude::*, px,
};

enum Dialog {
    Labels {
        context: String,
        /// Why the labels were not saved.
        error: Option<String>,
    },
    /// The contexts the user is asked about, which are the ones that are read.
    TlsSecrets { contexts: Vec<String> },
}

pub(super) struct Dialogs {
    open: Option<Dialog>,
    focus: FocusHandle,
    return_focus: Option<FocusHandle>,
    environment: Entity<InputState>,
    team: Entity<InputState>,
    _subscriptions: [Subscription; 2],
}

impl Dialogs {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Inspector>) -> Self {
        let environment = cx.new(|cx| InputState::new(window, cx).placeholder("Production"));
        let team = cx.new(|cx| InputState::new(window, cx).placeholder("Platform"));
        let subscriptions = [&environment, &team].map(|input| {
            cx.subscribe_in(input, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.save_fleet_labels(window, cx);
                }
            })
        });
        Self {
            open: None,
            focus: cx.focus_handle(),
            return_focus: None,
            environment,
            team,
            _subscriptions: subscriptions,
        }
    }

    /// Closes without giving the focus back, for a page that is gone.
    pub(super) fn forget(&mut self) {
        self.open = None;
        self.return_focus = None;
    }
}

impl Inspector {
    pub(super) fn edit_fleet_labels(
        &mut self,
        context: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let labels = self
            .persisted
            .context_labels
            .get(context)
            .cloned()
            .unwrap_or_default();
        let dialogs = &mut self.fleet.dialogs;
        dialogs.return_focus = window.focused(cx);
        dialogs.open = Some(Dialog::Labels {
            context: context.to_owned(),
            error: None,
        });
        for (input, value) in [
            (&dialogs.environment, labels.environment),
            (&dialogs.team, labels.team),
        ] {
            input.update(cx, |input, cx| {
                input.set_value(value.unwrap_or_default(), window, cx);
            });
        }
        let first = dialogs.environment.read(cx).focus_handle(cx);
        first.focus(window, cx);
        cx.notify();
    }

    /// Asks before the first read of TLS Secrets of the shown contexts.
    pub(super) fn ask_fleet_tls(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let contexts = self.unread_tls_contexts();
        if contexts.is_empty() {
            return;
        }
        let dialogs = &mut self.fleet.dialogs;
        dialogs.return_focus = window.focused(cx);
        dialogs.open = Some(Dialog::TlsSecrets { contexts });
        dialogs.focus.focus(window, cx);
        cx.notify();
    }

    fn close_fleet_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dialogs = &mut self.fleet.dialogs;
        if dialogs.open.take().is_none() {
            return;
        }
        dialogs
            .return_focus
            .take()
            .unwrap_or_else(|| self.focus.clone())
            .focus(window, cx);
        cx.notify();
    }

    fn save_fleet_labels(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dialogs = &self.fleet.dialogs;
        let Some(Dialog::Labels { context, .. }) = &dialogs.open else {
            return;
        };
        let labels = ContextLabels {
            environment: label(&dialogs.environment.read(cx).value()),
            team: label(&dialogs.team.read(cx).value()),
        };
        let context = context.clone();
        let previous = self.persisted.context_labels.clone();
        if labels == ContextLabels::default() {
            self.persisted.context_labels.remove(&context);
        } else {
            self.persisted.context_labels.insert(context, labels);
        }
        self.save_preferences(cx);
        if let Some(message) = self.persistence_error.clone() {
            self.persisted.context_labels = previous;
            if let Some(Dialog::Labels { error, .. }) = &mut self.fleet.dialogs.open {
                *error = Some(message);
            }
            cx.notify();
            return;
        }
        self.close_fleet_dialog(window, cx);
    }

    /// The consent covers these contexts until the page closes.
    fn read_fleet_tls(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Dialog::TlsSecrets { contexts }) = &self.fleet.dialogs.open else {
            return;
        };
        let contexts = contexts.clone();
        self.close_fleet_dialog(window, cx);
        self.fleet.tls_contexts.extend(contexts.iter().cloned());
        for index in 0..self.fleet.contexts.len() {
            if contexts.contains(&self.fleet.contexts[index].context) {
                self.read_fleet_context(index, cx);
            }
        }
    }

    pub(in crate::inspector) fn fleet_dialog(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let focus = self.fleet.dialogs.focus.clone();
        let dialog = match self.fleet.dialogs.open.as_ref()? {
            Dialog::Labels { context, error } => {
                self.fleet_labels_dialog(context, error.as_deref(), cx)
            }
            Dialog::TlsSecrets { contexts } => fleet_tls_dialog(contexts, cx),
        };
        let dialog = dialog
            .track_focus(&focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    this.close_fleet_dialog(window, cx);
                    cx.stop_propagation();
                }
            }))
            .on_mouse_down_out(cx.listener(|this, _, window, cx| {
                this.close_fleet_dialog(window, cx);
            }));
        Some(
            div()
                .id("fleet-dialog-overlay")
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
                .focus_trap("fleet-dialog-trap", &focus)
                .into_any_element(),
        )
    }

    fn fleet_labels_dialog(
        &self,
        context: &str,
        error: Option<&str>,
        cx: &mut Context<Self>,
    ) -> ObservedElement<Stateful<Div>> {
        let field = |name: &'static str, id: &'static str, input: &Entity<InputState>| {
            parts::stack(4.).child(ui::medium(ui::xs(name))).child(
                Input::new(input)
                    .id(id)
                    .aria_label(name)
                    .h(px(28.))
                    .text_xs(),
            )
        };
        let dialogs = &self.fleet.dialogs;
        frame(format!("Labels of {context}"))
            .child(ui::muted(ui::xs(
                "Labels group contexts on this page. They change nothing in the cluster.",
            )))
            .child(field(
                "Environment",
                "fleet-label-environment",
                &dialogs.environment,
            ))
            .child(field("Team", "fleet-label-team", &dialogs.team))
            .children(error.map(|error| {
                ui::xs(error.to_owned())
                    .text_color(Tokens::destructive())
                    .id("fleet-label-error")
                    .test_support()
                    .role(Role::Alert)
                    .aria_label(error.to_owned())
            }))
            .child(footer(
                confirm("fleet-label-save", "Save labels").on_click(
                    cx.listener(|this, _, window, cx| this.save_fleet_labels(window, cx)),
                ),
                cx,
            ))
    }
}

fn fleet_tls_dialog(
    asked: &[String],
    cx: &mut Context<Inspector>,
) -> ObservedElement<Stateful<Div>> {
    let contexts = plural(asked.len(), "context");
    let explanation = format!(
        "KubeCove lists the TLS Secrets of {contexts} and shows only when their certificates end. Kubernetes sends whole Secrets to the KubeCove backend, including private keys, and can record the read in its audit log."
    );
    frame("Read TLS Secrets?".into())
        .child(parts::text(
            "fleet-tls-explanation",
            explanation,
            Tokens::muted_foreground(),
        ))
        .child(
            parts::stack(4.)
                .id("fleet-tls-contexts")
                .test_support()
                .role(Role::List)
                .aria_label("Contexts to read")
                .max_h(px(160.))
                .overflow_y_scroll()
                .children(asked.iter().map(|context| ui::xs(context.clone()))),
        )
        .child(ui::muted(ui::xs(
            "Refresh fleet reads them again until you leave this page.",
        )))
        .child(footer(
            confirm("fleet-tls-confirm", "Read TLS Secrets")
                .on_click(cx.listener(|this, _, window, cx| this.read_fleet_tls(window, cx))),
            cx,
        ))
}

fn frame(title: String) -> ObservedElement<Stateful<Div>> {
    ui::card()
        .id("fleet-dialog")
        .test_support()
        .role(Role::Dialog)
        .aria_label(title.clone())
        .w_full()
        .max_w(px(448.))
        .p(px(16.))
        .gap(px(12.))
        .child(ui::heading(title, 14., 20.))
}

fn confirm(id: &'static str, label: &'static str) -> ObservedElement<Stateful<Div>> {
    button(Variant::Default, 28., false)
        .id(id)
        .test_support()
        .role(Role::Button)
        .aria_label(label)
        .child(label)
}

fn footer(confirm: impl IntoElement, cx: &mut Context<Inspector>) -> Div {
    div()
        .flex()
        .flex_wrap()
        .justify_end()
        .gap(px(8.))
        .child(
            button(Variant::Outline, 28., false)
                .id("fleet-dialog-cancel")
                .test_support()
                .role(Role::Button)
                .aria_label("Cancel")
                .child("Cancel")
                .on_click(cx.listener(|this, _, window, cx| this.close_fleet_dialog(window, cx))),
        )
        .child(confirm)
}
