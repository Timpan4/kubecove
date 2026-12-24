//! Native controls for the same connection choices exposed by the Svelte dialog.
use super::super::{
    Inspector,
    controls::{Variant, button},
    detail::Detail,
};
use super::connection::{ConnectStep, Preference};
use crate::targets::TestSupportExt;
use crate::{theme::Tokens, ui};
use gpui_kit::{
    Context, Div, Window,
    component::input::{Input, Textarea},
    div,
    prelude::*,
    px,
};
use kubecove_lib::models::ArgoConfirmedTarget;
use kubecove_lib::models::redact_sensitive_detail;

impl Inspector {
    pub(in crate::inspector) fn argo_connection_open(&self) -> bool {
        self.argo.connections.dialog
    }

    pub(super) fn open_argo_connection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.argo.connections.editing = None;
        self.argo.connections.step.clear_preview();
        // The detail panel opens its own dialog. Inside the GitOps page dialog this
        // button only shows the form, so that dialog keeps its own choices.
        if !self.argo.connections.dialog {
            self.argo.connections.host = super::connection::DialogHost::Detail;
        }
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
        self.settle_argo_source();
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
        let choices = state.choices();
        let fields = state.fields();
        let mut panel = super::panels::panel().flex().flex_col().gap(px(8.)).child(
            button(Variant::Outline, 24., false)
                .id("argo-connect-open")
                .test_support()
                .child(if self.argo_connection_id().is_some() {
                    "Manage connection"
                } else {
                    "Connect Argo CD"
                })
                .on_click(cx.listener(|this, _, window, cx| this.open_argo_connection(window, cx))),
        );
        panel = panel.child(ui::sm("Argo CD connection"));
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
        panel = panel.child(
            div()
                .flex()
                .gap(px(8.))
                .children(["Automatic", "Kubernetes"].map(|label| {
                    button(Variant::Outline, 24., false)
                        .id(gpui_kit::SharedString::from(format!(
                            "argo-preference:{label}"
                        )))
                        .test_support()
                        .child(label)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.argo.connections.selected = if label == "Automatic" {
                                Preference::Automatic
                            } else {
                                Preference::Kubernetes
                            };
                            this.persist_argo_preferences(cx);
                            this.reload_argo(window, cx);
                        }))
                })),
        );
        panel = panel.child(
            button(Variant::Outline, 24., false)
                .id("argo-external")
                .test_support()
                .aria_label("External URL")
                .aria_toggled(toggled(choices.endpoint.is_none()))
                .child("External URL")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.argo.connections.choices_mut().source_chosen = true;
                    this.argo.connections.choices_mut().endpoint = None;
                    this.argo.connections.editing = None;
                    this.argo.connections.step.clear_preview();
                    cx.notify();
                })),
        );
        for server in &state.servers {
            if let Some(reason) = &server.unavailable_reason {
                panel = panel.child(ui::muted(ui::xs(format!("{}: {reason}", server.name))));
                continue;
            }
            let Some(endpoint) = server.endpoint.clone() else {
                continue;
            };
            panel = panel.child(
                button(Variant::Outline, 24., false)
                    .id(gpui_kit::SharedString::from(format!(
                        "argo-server:{}",
                        server.id
                    )))
                    .test_support()
                    .aria_label(super::profiles::endpoint_label(&endpoint))
                    .aria_toggled(toggled(
                        choices
                            .endpoint
                            .as_ref()
                            .is_some_and(|chosen| same_server(chosen, &endpoint)),
                    ))
                    .child(format!(
                        "{}{}",
                        super::profiles::endpoint_label(&endpoint),
                        if server.argo_labeled {
                            ""
                        } else {
                            " · No Argo CD label"
                        }
                    ))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.argo.connections.choices_mut().source_chosen = true;
                        this.argo.connections.choices_mut().endpoint = Some(endpoint.clone());
                        this.argo.connections.editing = None;
                        this.argo.connections.step.clear_preview();
                        cx.notify();
                    })),
            );
        }
        if choices.endpoint.is_none() {
            panel = panel
                .child(
                    Input::new(&fields.url)
                        .id("argo-url")
                        .aria_label("Argo CD server URL"),
                )
                .child(ui::xs("Custom CA PEM (session only)"))
                .child(
                    div().id("argo-ca").test_support().child(
                        Textarea::new(&fields.ca)
                            .accessibility_id("argo-ca-input")
                            .aria_label("Custom CA PEM (session only)"),
                    ),
                )
                .child(
                    button(Variant::Outline, 24., false)
                        .id("argo-insecure")
                        .test_support()
                        .aria_label("Accept invalid TLS certificate for this session")
                        .aria_toggled(toggled(choices.insecure))
                        .child(format!(
                            "Accept invalid TLS certificate for this session: {}",
                            choices.insecure
                        ))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.argo.connections.choices_mut().insecure ^= true;
                            cx.notify();
                        })),
                );
            if choices.insecure {
                panel = panel.child(
                    ui::xs("Insecure session. Certificate validation is disabled and never saved.")
                        .id("argo-insecure-warning")
                        .test_support()
                        .aria_label("Certificate validation is disabled and never saved.")
                        .text_color(Tokens::destructive()),
                );
            }
        }
        if choices.endpoint.is_some() {
            panel = panel.child(div().flex().gap(px(8.)).children(["https", "http"].map(|scheme| {
                button(Variant::Outline, 24., state.busy()).id(gpui_kit::SharedString::from(format!("argo-protocol:{scheme}"))).test_support().child(scheme.to_uppercase())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(kubecove_lib::models::ArgoServerEndpoint::ServiceTunnel { scheme: value, .. }) = this.argo.connections.choices_mut().endpoint.as_mut() { *value = scheme.into(); }
                        this.argo.connections.step.clear_preview();
                        cx.notify();
                    }))
            })))
                .child(ui::muted(ui::xs("HTTPS pins the server certificate you confirm. HTTP sends the credential without TLS inside the private tunnel.")))
                .child(Input::new(&fields.root_path).id("argo-root-path").aria_label("Root path"))
                .child(Input::new(&fields.tls_name).id("argo-tls-name").aria_label("TLS server name"));
        }
        panel = panel.child(
            div()
                .flex()
                .gap(px(8.))
                .children(["Token", "Local login"].map(|label| {
                    button(Variant::Outline, 24., false)
                        .id(gpui_kit::SharedString::from(format!("argo-auth:{label}")))
                        .test_support()
                        .aria_label(label)
                        .aria_toggled(toggled(choices.local == (label == "Local login")))
                        .child(label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.argo.connections.choices_mut().local = label == "Local login";
                            cx.notify();
                        }))
                })),
        );
        if choices.local {
            panel = panel
                .child(
                    Input::new(&fields.credential.username)
                        .id("argo-username")
                        .aria_label("Username"),
                )
                .child(
                    Input::new(&fields.credential.password)
                        .id("argo-password")
                        .aria_label("Password"),
                );
        } else {
            panel = panel.child(
                Input::new(&fields.credential.token)
                    .id("argo-token")
                    .aria_label("Argo CD token"),
            );
        }
        panel = panel.child(
            button(Variant::Outline, 24., false)
                .id("argo-remember")
                .test_support()
                .aria_label("Remember credential in native keyring")
                .aria_toggled(toggled(choices.remember))
                .child(format!(
                    "Remember credential in native keyring: {}",
                    choices.remember
                ))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.argo.connections.choices_mut().remember ^= true;
                    cx.notify();
                })),
        );
        if let ConnectStep::ConfirmTarget { preview, .. } = &state.step {
            let target = ArgoConfirmedTarget {
                namespace: preview.namespace.clone(),
                service_name: preview.service_name.clone(),
                pod_name: Some(preview.pod_name.clone()),
                certificate_sha256: preview.certificate_sha256.clone(),
            };
            panel = panel.child(ui::sm("Confirm tunnel target"))
                .child(ui::xs("Your Argo CD credential will be sent to this workload. A workload behind this Service can receive it."))
                .child(ui::xs(format!("Namespace {} · Service {} · Pod {}", preview.namespace, preview.service_name, preview.pod_name)).id("argo-tunnel-target").test_support().aria_label(format!("{} {} {}", preview.namespace, preview.service_name, preview.pod_name)))
                .when_some(preview.certificate_sha256.clone(), |p, sha| p.child(ui::xs(format!("SHA-256 {sha}. Only this certificate is accepted later. If Argo CD replaces it, you confirm again."))))
                .child(ui::xs("Continue only if you recognise this workload as your Argo CD server."))
                .child(button(Variant::Default, 24., state.busy()).id("argo-tunnel-confirm").test_support().child("Confirm and connect")
                    .on_click(cx.listener(move |this, _, window, cx| this.connect_argo_profile(Some(target.clone()), window, cx))));
        }
        panel = panel
            .child(
                button(Variant::Default, 24., state.busy())
                    .id("argo-connect-submit")
                    .test_support()
                    .child(if state.busy() {
                        "Connecting…"
                    } else {
                        "Connect"
                    })
                    .on_click(cx.listener(|this, _, window, cx| {
                        // The form always makes a new connection, as on the web, even after a
                        // saved profile's sign-in failed.
                        if !this.argo.connections.busy() {
                            this.argo.connections.editing = None;
                        }
                        this.connect_argo_profile(None, window, cx)
                    })),
            )
            .child(
                button(Variant::Outline, 24., false)
                    .id("argo-connect-cancel")
                    .test_support()
                    .child("Cancel")
                    .on_click(cx.listener(|this, _, _, cx| this.cancel_argo_connection(cx))),
            );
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
        panel.when_some(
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
        )
    }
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
