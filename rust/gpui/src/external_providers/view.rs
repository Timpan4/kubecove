//! The provider panel, in Settings and in the "Metrics providers" dialog.

use super::controls::{alert, choice, note, read_error};
use super::form::{Form, endpoint_text};
use super::{Check, ExternalProviders};
use crate::focus_reveal::RevealFocusExt as _;
use crate::inspector::Inspector;
use crate::inspector::controls::{Variant, button};
use crate::targets::TestSupportExt;
use crate::theme::Tokens;
use crate::ui;
use gpui_kit::{
    AnyElement, Context, Div, KeyDownEvent, MouseButton, Role, SharedString, Window,
    base::FocusTrapElement, div, prelude::*, px, relative,
};
use kubecove_lib::models::{
    ExternalProviderKind, ExternalProviderProfile, ExternalProviderState, redact_sensitive_detail,
};

fn state_text(state: ExternalProviderState) -> &'static str {
    match state {
        ExternalProviderState::Reachable => "Reachable",
        ExternalProviderState::Denied => "Access denied",
        ExternalProviderState::Unreachable => "Unreachable",
        ExternalProviderState::Incompatible => "Incompatible",
    }
}

fn check_result(id: &str, check: &Check) -> AnyElement {
    let (state, message, tone) = match check {
        Check::Running { .. } => ("Checking…", String::new(), Tokens::muted_foreground()),
        Check::Settled(Ok(check)) => (
            state_text(check.state),
            check.message.clone(),
            if check.state == ExternalProviderState::Reachable {
                Tokens::foreground()
            } else {
                Tokens::destructive()
            },
        ),
        Check::Settled(Err(error)) => (
            "Check failed",
            redact_sensitive_detail(&error.message),
            Tokens::destructive(),
        ),
    };
    let version = match check {
        Check::Settled(Ok(check)) => check.version.clone(),
        _ => None,
    };
    div()
        .flex()
        .flex_wrap()
        .gap_x(px(8.))
        .id(SharedString::from(format!("metrics-provider-status:{id}")))
        .test_support()
        .role(Role::Status)
        .aria_label(state)
        .aria_description(message.clone())
        .child(ui::medium(ui::xs(state)).text_color(tone))
        .when(!message.is_empty(), |line| {
            line.child(ui::muted(ui::xs(message)).min_w_0())
        })
        .children(version.map(|version| ui::muted(ui::xs(format!("Version {version}")))))
        .into_any_element()
}

impl Inspector {
    fn external_provider_row(
        &self,
        provider: &ExternalProviderProfile,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let panel = &self.settings.external_providers;
        let id = &provider.id;
        let check = panel.checks.get(id);
        let checking = matches!(check, Some(Check::Running { .. }));
        let check_label = format!("Check {}", provider.name);
        let remove_label = format!("Remove {}", provider.name);
        let (check_id, remove_id) = (id.clone(), id.clone());
        let kind = match provider.kind {
            ExternalProviderKind::Prometheus => "Prometheus",
            ExternalProviderKind::OpenCost => "OpenCost",
        };
        let labels: Vec<_> = provider
            .cluster_labels
            .iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect();
        let stored = if provider.managed {
            Some(("managed", "Set by the server operator"))
        } else if provider.credential_stored {
            Some(("credential", "Credential stored"))
        } else {
            None
        };
        let mut actions = div().flex().flex_none().gap(px(8.)).child(
            button(Variant::Outline, 24., checking)
                .child("Check")
                .id(SharedString::from(format!("metrics-provider-check:{id}")))
                .test_support()
                .role(Role::Button)
                .aria_label(check_label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !matches!(
                        this.settings.external_providers.checks.get(&check_id),
                        Some(Check::Running { .. })
                    ) {
                        this.check_external_provider(check_id.clone(), cx);
                    }
                })),
        );
        if !provider.managed {
            actions = actions.child(
                button(Variant::Outline, 24., busy)
                    .child("Remove")
                    .id(SharedString::from(format!("metrics-provider-remove:{id}")))
                    .test_support()
                    .role(Role::Button)
                    .aria_label(remove_label)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.remove_external_provider(remove_id.clone(), window, cx);
                    })),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .p(px(8.))
            .rounded(px(8.))
            .border_1()
            .border_color(Tokens::border())
            .id(SharedString::from(format!("metrics-provider:{id}")))
            .test_support()
            .role(Role::Group)
            .aria_label(provider.name.clone())
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_start()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w(px(160.))
                            .gap(px(2.))
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap(px(8.))
                                    .child(ui::medium(ui::xs(provider.name.clone())).min_w_0())
                                    .child(ui::outline_badge(kind)),
                            )
                            .child(note(
                                format!("metrics-provider-endpoint:{id}"),
                                endpoint_text(&provider.endpoint),
                            ))
                            .children((!labels.is_empty()).then(|| {
                                note(
                                    format!("metrics-provider-labels:{id}"),
                                    format!("Cluster labels: {}", labels.join(", ")),
                                )
                            }))
                            .children(stored.map(|(name, text)| {
                                note(format!("metrics-provider-{name}:{id}"), text)
                            })),
                    )
                    .child(actions),
            )
            .children(check.map(|check| check_result(id, check)))
            .into_any_element()
    }

    fn external_providers_panel(&self, panel: &ExternalProviders, cx: &mut Context<Self>) -> Div {
        let busy = panel.writing.is_some();
        let list = panel.list.data();
        let mut body = div().flex().flex_col().min_w_0().gap(px(12.));
        if panel.contexts.len() > 1 {
            let contexts = panel
                .contexts
                .iter()
                .map(|context| (context.clone(), context.clone()))
                .collect();
            body = body.child(choice(
                "metrics-providers-context",
                "Context",
                contexts,
                &panel.context,
                |this, context, _, cx| this.choose_providers_context(context, cx),
                cx,
            ));
        }
        if let Some(error) = panel.list.failure().or(panel.list.refresh_error()) {
            body = body.child(read_error(
                "metrics-providers-failure",
                "Metrics providers could not be read",
                error,
                panel.list.fetching(),
                |this, cx| this.load_external_providers(cx),
                cx,
            ));
        }
        let pending = panel.list.pending() && panel.list.fetching();
        if self.loading.phase("metrics-providers", pending).shown() {
            body = body.child(note("metrics-providers-loading", "Loading providers…"));
        }
        let Some(list) = list else {
            return body;
        };
        if list.providers.is_empty() {
            body = body.child(note(
                "metrics-providers-empty",
                "No provider is registered for this context.",
            ));
        }
        body = body.children(
            list.providers
                .iter()
                .map(|provider| self.external_provider_row(provider, busy, cx)),
        );
        let error = panel.error.as_deref().map(redact_sensitive_detail);
        if let Some(form) = &panel.form {
            return body.child(self.external_provider_form(
                form,
                list.url_allowed,
                busy,
                error,
                cx,
            ));
        }
        let add = button(Variant::Outline, 28., busy)
            .child("Add provider")
            .id("metrics-providers-add")
            .test_support()
            .role(Role::Button)
            .aria_label("Add provider")
            .on_click(cx.listener(|this, _, window, cx| {
                this.add_external_provider(window, cx);
            }));
        body.children(error.map(|error| alert("metrics-providers-error", error)))
            .child(div().flex().child(add))
    }

    fn add_external_provider(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings.external_providers.writing.is_some() {
            return;
        }
        let form = Form::new(window, cx);
        form.focus(window, cx);
        let panel = &mut self.settings.external_providers;
        panel.error = None;
        panel.form = Some(form);
        cx.notify();
    }

    pub(super) fn cancel_external_provider(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let panel = &mut self.settings.external_providers;
        if panel.writing.is_some() {
            return;
        }
        panel.form = None;
        panel.error = None;
        if panel.dialog {
            panel.dialog_focus.focus(window, cx);
        }
        cx.notify();
    }

    /// The settings category. Settings search finds it by its row in `settings.rs`.
    pub(in crate::inspector) fn external_providers_section(
        &self,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let panel = &self.settings.external_providers;
        if panel.context.is_empty() {
            return note(
                "metrics-providers-no-workspace",
                "Open a workspace to see its external providers.",
            );
        }
        self.external_providers_panel(panel, cx).into_any_element()
    }

    /// The dialog over the section it was opened from.
    pub(in crate::inspector) fn external_providers_dialog(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let panel = &self.settings.external_providers;
        if !panel.dialog {
            return None;
        }
        let done = button(Variant::Outline, 28., false)
            .child("Done")
            .id("metrics-providers-done")
            .test_support()
            .role(Role::Button)
            .aria_label("Done")
            .on_click(cx.listener(|this, _, window, cx| this.close_external_providers(window, cx)));
        let dialog = ui::card()
            .id("metrics-providers-dialog")
            .test_support()
            .role(Role::Dialog)
            .aria_label("Metrics providers")
            .track_focus(&panel.dialog_focus)
            .w_full()
            .max_w(px(576.))
            .max_h(relative(0.9))
            .p(px(16.))
            .gap(px(16.))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key != "escape" {
                    return;
                }
                if this.settings.external_providers.form.is_some() {
                    this.cancel_external_provider(window, cx);
                } else {
                    this.close_external_providers(window, cx);
                }
                cx.stop_propagation();
            }))
            // A press outside keeps an open form, which would lose what was typed.
            .on_mouse_down_out(cx.listener(|this, _, window, cx| {
                if this.settings.external_providers.form.is_none() {
                    this.close_external_providers(window, cx);
                }
            }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(ui::heading("Metrics providers", 14., 20.))
                    .child(ui::muted(ui::xs(format!(
                        "Metric history and cost for {}. They are also in Settings, External providers.",
                        panel.context
                    )))),
            )
            .child(
                div()
                    .id("metrics-providers-scroll")
                    .test_support()
                    .flex()
                    .flex_col()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(self.external_providers_panel(panel, cx))
                    .reveal_focus(),
            )
            .child(div().flex().justify_end().child(done));
        Some(
            div()
                .id("metrics-providers-overlay")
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
                .focus_trap("metrics-providers-trap", &panel.dialog_focus)
                .into_any_element(),
        )
    }
}
