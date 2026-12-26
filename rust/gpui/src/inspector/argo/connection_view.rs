//! Native controls for the same connection choices exposed by the Svelte dialog.
use super::super::{
    Inspector,
    controls::{Variant, button},
    detail::Detail,
};
use super::connection::ConnectStep;
use crate::targets::TestSupportExt;
use crate::{theme::Tokens, ui};
use gpui_kit::{Context, Div, Window, div, prelude::*, px};
use kubecove_lib::models::ArgoConfirmedTarget;
use kubecove_lib::models::redact_sensitive_detail;

impl Inspector {
    pub(in crate::inspector) fn argo_connection_open(&self) -> bool {
        self.argo.connections.dialog
    }

    pub(super) fn open_argo_connection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.argo.connections.host = super::connection::DialogHost::Detail;
        self.show_argo_connection_form(window, cx);
    }
    /// Opens the GitOps page's dialog on its connection form, as the web's page dialog does.
    pub(in crate::inspector) fn open_argo_connection_page(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.argo.connections.host = super::connection::DialogHost::Page;
        self.show_argo_connection_form(window, cx);
    }
    /// Typed text stays, as the web keeps it until the dialog unmounts or a submit clears it.
    fn show_argo_connection_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.argo.connections.editing = None;
        self.argo.connections.step.clear_preview();
        self.settle_argo_source(window, cx);
        self.argo.connections.dialog = true;
        self.focus_argo_connection_dialog(window, cx);
        self.discover_argo_servers(window, cx);
        cx.notify();
    }
    /// Moves focus into the connection dialog once it is rendered, so its
    /// focus trap governs Tab from the first press.
    pub(super) fn focus_argo_connection_dialog(&self, window: &mut Window, cx: &mut Context<Self>) {
        let focus = self.argo.connections.dialog_focus.clone();
        cx.defer_in(window, move |_, window, cx| focus.focus(window, cx));
    }
    pub(super) fn argo_connection_panel(&self, cx: &mut Context<Self>) -> Div {
        let state = &self.argo.connections;
        if state.dialog {
            return div();
        }
        if let Detail::Ready(detail) = &self.detail
            && !self.argo_detail_in_primary()
        {
            let text = format!(
                "Uses the Kubernetes API of {}. A connected Argo CD profile works only in the primary context, {}.",
                detail.data.summary.cluster, self.scope.context
            );
            return super::panels::panel().child(
                ui::muted(ui::xs(text.clone()))
                    .w_full()
                    .min_w_0()
                    .id("argo-other-context")
                    .test_support()
                    .aria_label(text),
            );
        }
        super::panels::panel().flex().flex_col().gap(px(8.))
            .child(gpui_kit::component::select::Select::new(&state.picker).id("argo-inspection-preference").w_full())
            .child(div().flex().flex_wrap().items_center().gap(px(8.))
                .child(ui::muted(ui::xs(if self.argo_connection_id().is_some() {
                    "Connected Argo CD authorization is evaluated during operation preflight."
                } else { "Argo RBAC is not evaluated. Exact manifests require a connected profile." })).flex_1().min_w_0())
                .child(button(Variant::Outline, 24., false).id("argo-connect-open").test_support().child(if self.argo_connection_id().is_some() { "Manage connection" } else { "Connect Argo CD" })
                    .on_click(cx.listener(|this, _, window, cx| this.open_argo_connection(window, cx)))))
    }
    /// The dialog's form. A closed dialog draws it until its exit ends, so it
    /// does not depend on the dialog being open.
    pub(super) fn argo_connection_content(&self, cx: &mut Context<Self>) -> Div {
        let state = &self.argo.connections;
        let mut panel = super::panels::panel()
            .p(px(18.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .gap(px(12.))
                    .items_center()
                    .border_b_1()
                    .border_color(Tokens::border())
                    .pb(px(14.))
                    .child(ui::icon("link-2", 22., Tokens::foreground()))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .child(ui::semibold(ui::text("Connect Argo CD", 18., 24.)))
                            .child(
                                ui::muted(ui::xs(format!(
                                    "{} · {}",
                                    self.workspace_name, self.scope.context
                                )))
                                .truncate(),
                            ),
                    )
                    .child(
                        button(Variant::Ghost, 28., false)
                            .id("argo-connection-close")
                            .test_support()
                            .aria_label("Close connection")
                            .child(ui::icon("x", 16., Tokens::muted_foreground()))
                            .on_click(
                                cx.listener(|this, _, _, cx| this.cancel_argo_connection(cx)),
                            ),
                    ),
            );
        for status in &state.profiles {
            let Some(p) = status
                .profile
                .as_ref()
                .filter(|p| self.argo_profile_matches(p))
            else {
                continue;
            };
            let saved = p.clone();
            let id = p.id.clone();
            let forget_id = id.clone();
            panel = panel.child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .id(gpui_kit::SharedString::from(format!(
                        "argo-saved:{}",
                        p.url
                    )))
                    .test_support()
                    .aria_label(format!(
                        "Saved {}{}",
                        p.url,
                        if p.remember_credential {
                            " · reconnects automatically"
                        } else {
                            ""
                        }
                    ))
                    .child(ui::xs(p.url.clone()))
                    .child(
                        button(Variant::Outline, 24., state.busy())
                            .id(gpui_kit::SharedString::from(format!("argo-profile:{id}")))
                            .test_support()
                            .aria_label(if status.connected {
                                "Disconnect"
                            } else {
                                "Reconnect"
                            })
                            .child(if status.connected {
                                "Disconnect"
                            } else {
                                "Reconnect"
                            })
                            .on_click(cx.listener(move |this, _, window, cx| {
                                // GPUI buttons drawn disabled still click, so a running read blocks here.
                                if this.argo.connections.busy() {
                                    return;
                                }
                                if this.argo.connections.profiles.iter().any(|s| {
                                    s.connected && s.profile.as_ref().is_some_and(|p| p.id == id)
                                }) {
                                    this.disconnect_argo_profile(id.clone(), window, cx);
                                } else if !saved.remember_credential {
                                    // Without a keyring credential, the profile asks for one in its own row.
                                    this.open_argo_sign_in(id.clone(), window, cx);
                                } else {
                                    this.argo.connections.editing = Some(saved.clone());
                                    this.argo.connections.step.clear_preview();
                                    let confirmed = match &saved.endpoint {
                                        kubecove_lib::models::ArgoServerEndpoint::ServiceTunnel { namespace, service_name, .. } => Some(ArgoConfirmedTarget { namespace: namespace.clone(), service_name: service_name.clone(), pod_name: None, certificate_sha256: None }),
                                        _ => None,
                                    };
                                    this.connect_argo_profile(confirmed, window, cx);
                                }
                            })),
                    )
                    .child(
                        button(Variant::Outline, 24., state.busy())
                            .id(gpui_kit::SharedString::from(format!(
                                "argo-forget:{forget_id}"
                            )))
                            .test_support()
                            .aria_label("Forget")
                            .child("Forget")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.forget_argo_profile(forget_id.clone(), window, cx)
                            })),
                    )
                    .children(
                        (!status.connected)
                            .then(|| self.argo_sign_in_row(p, cx))
                            .flatten(),
                    ),
            );
        }
        if let Some(error) = state
            .discovery_error
            .as_deref()
            .map(redact_sensitive_detail)
        {
            panel = panel
                .child(
                    ui::xs(error.clone())
                        .id("argo-discovery-error")
                        .test_support()
                        .aria_label(error.clone()),
                )
                .child(
                    button(Variant::Outline, 24., false)
                        .id("argo-discovery-retry")
                        .test_support()
                        .child("Retry")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.discover_argo_servers(window, cx)
                        })),
                );
        }
        if let ConnectStep::ConfirmTarget {
            preview, endpoint, ..
        } = &state.step
        {
            let target = ArgoConfirmedTarget {
                namespace: preview.namespace.clone(),
                service_name: preview.service_name.clone(),
                pod_name: Some(preview.pod_name.clone()),
                certificate_sha256: preview.certificate_sha256.clone(),
            };
            let back = button(Variant::Outline, 28., false)
                .id("argo-review-back")
                .test_support()
                .child("Back")
                .on_click(cx.listener(|this, _, window, cx| {
                    this.argo.connections.step.clear_preview();
                    this.focus_argo_connection_dialog(window, cx);
                    cx.notify();
                }));
            let confirm = button(Variant::Default, 28., state.busy())
                .id("argo-tunnel-confirm")
                .test_support()
                .child("Confirm and connect")
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.connect_argo_profile(Some(target.clone()), window, cx)
                }));
            let workload = format!(
                "{} {} {}",
                preview.namespace, preview.service_name, preview.pod_name
            );
            let mut review = panel
                .child(ui::semibold(ui::sm("Confirm tunnel target")))
                .child(ui::xs("Your Argo CD credential will be sent to this workload. A workload behind this Service can receive it."))
                .child(ui::xs(super::profiles::endpoint_label(endpoint)))
                .child(ui::xs(format!("Pod {}",preview.pod_name)).id("argo-tunnel-target").test_support().aria_label(workload));
            let labeled = state.servers.iter().any(|server| {
                server.argo_labeled
                    && server
                        .endpoint
                        .as_ref()
                        .is_some_and(|candidate| same_server(endpoint, candidate))
            });
            if !labeled {
                let warning = "Could not verify the standard Argo CD Service label (app.kubernetes.io/part-of=argocd).";
                review = review.child(
                    ui::xs(warning)
                        .text_color(Tokens::destructive())
                        .id("argo-review-unlabeled")
                        .test_support()
                        .aria_label(warning),
                );
            }
            if let Some(sha) = &preview.certificate_sha256 {
                let fingerprint = sha
                    .as_bytes()
                    .chunks(2)
                    .map(String::from_utf8_lossy)
                    .collect::<Vec<_>>()
                    .join(":");
                review = review.child(ui::xs(format!("SHA-256 {fingerprint}")))
                    .child(ui::muted(ui::xs("Only this certificate is accepted later. If Argo CD replaces it, you confirm again.")));
            } else {
                let warning = "HTTP sends credentials without TLS. Any pod behind this service can receive them.";
                review = review.child(
                    ui::xs(warning)
                        .text_color(Tokens::destructive())
                        .id("argo-review-http")
                        .test_support()
                        .aria_label(warning),
                );
            }
            return review
                .child(ui::xs(
                    "Continue only if you recognise this workload as your Argo CD server.",
                ))
                .child(footer().child(cancel(cx)).child(back).child(confirm));
        }
        panel = panel.child(self.argo_setup(cx));
        if let ConnectStep::Failed {
            reconfirm: Some(profile),
            ..
        } = &state.step
        {
            let profile = profile.clone();
            panel = panel.child(
                button(Variant::Outline, 24., state.busy())
                    .id("argo-target-retry")
                    .test_support()
                    .child("Confirm target again")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if this.argo.connections.busy() {
                            return;
                        }
                        this.argo.connections.editing = Some(profile.clone());
                        this.preview_argo_target(
                            profile.endpoint.clone(),
                            Some(profile.clone()),
                            window,
                            cx,
                        )
                    })),
            );
        }
        // Error text can quote a request URL or header with a credential, as on the web.
        panel = panel.when_some(
            state.step.error().map(redact_sensitive_detail),
            |p, error| {
                p.child(
                    ui::xs(error.clone())
                        .id("argo-connection-error")
                        .test_support()
                        .aria_label(error)
                        .text_color(Tokens::destructive()),
                )
            },
        );
        panel.child(
            footer().child(cancel(cx)).child(
                button(Variant::Default, 28., !state.ready_to_connect(cx))
                    .id("argo-connect-submit")
                    .test_support()
                    .child(if state.busy() {
                        "Connecting…"
                    } else if state.choices().uses_service() {
                        "Review connection"
                    } else {
                        "Connect"
                    })
                    .on_click(cx.listener(|this, _, window, cx| {
                        // The form always makes a new connection, as on the web, even after a
                        // saved profile's sign-in failed.
                        if !this.argo.connections.ready_to_connect(cx) {
                            return;
                        }
                        this.argo.connections.editing = None;
                        this.connect_argo_profile(None, window, cx)
                    })),
            ),
        )
    }
}
fn footer() -> Div {
    div()
        .flex()
        .flex_wrap()
        .justify_end()
        .gap(px(8.))
        .border_t_1()
        .border_color(Tokens::border())
        .pt(px(12.))
}
fn cancel(cx: &mut Context<Inspector>) -> gpui_kit::AnyElement {
    button(Variant::Ghost, 28., false)
        .id("argo-connect-cancel")
        .test_support()
        .child("Cancel")
        .on_click(cx.listener(|this, _, _, cx| this.cancel_argo_connection(cx)))
        .into_any_element()
}
/// Whether the chosen endpoint is this discovered Service, whatever protocol edits it carries,
/// as the web's server radios compare server ids.
pub(super) fn same_server(
    chosen: &kubecove_lib::models::ArgoServerEndpoint,
    server: &kubecove_lib::models::ArgoServerEndpoint,
) -> bool {
    use kubecove_lib::models::ArgoServerEndpoint::ServiceTunnel;
    match (chosen, server) {
        (
            ServiceTunnel {
                namespace,
                service_name,
                service_port,
                ..
            },
            ServiceTunnel {
                namespace: n,
                service_name: s,
                service_port: p,
                ..
            },
        ) => (namespace, service_name, service_port) == (n, s, p),
        _ => false,
    }
}

/// The checked state the web's switches and radios expose.
pub(super) fn toggled(on: bool) -> gpui_kit::accesskit::Toggled {
    if on {
        gpui_kit::accesskit::Toggled::True
    } else {
        gpui_kit::accesskit::Toggled::False
    }
}
