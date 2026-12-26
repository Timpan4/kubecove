//! Quick setup controls shared by the GitOps and Application dialogs.
use super::super::{
    Inspector,
    controls::{Variant, button},
};
use super::connection::{ServerSource, connectable_endpoint};
use super::connection_view::{same_server, toggled};
use crate::{targets::TestSupportExt, theme::Tokens, ui};
use gpui_kit::{
    Context, Div, Window,
    component::input::{Input, Textarea},
    div,
    prelude::*,
    px,
};
use kubecove_lib::models::ArgoServerEndpoint;

fn group() -> Div {
    div()
        .flex()
        .min_w_0()
        .gap(px(3.))
        .p(px(3.))
        .rounded(px(9.))
        .bg(Tokens::muted())
}
fn segment(on: bool) -> Div {
    button(
        if on { Variant::Outline } else { Variant::Ghost },
        28.,
        false,
    )
    .when(on, |b| b.bg(Tokens::card()).shadow_sm())
    .when(!on, |b| b.text_color(Tokens::muted_foreground()))
}
fn checkbox(on: bool) -> Div {
    div()
        .size(px(15.))
        .rounded(px(4.))
        .border_1()
        .border_color(Tokens::input())
        .flex()
        .items_center()
        .justify_center()
        .when(on, |b| {
            b.bg(Tokens::primary())
                .child(ui::icon("check", 11., Tokens::primary_foreground()))
        })
}
impl Inspector {
    fn choose_service(
        &mut self,
        endpoint: ArgoServerEndpoint,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let state = &mut self.argo.connections;
        if !state
            .choices()
            .endpoint
            .as_ref()
            .is_some_and(|current| same_server(current, &endpoint))
        {
            state.fields().clear_overrides(window, cx);
        }
        let choices = state.choices_mut();
        choices.endpoint = Some(endpoint);
        choices.services_open = false;
        choices.source = Some(ServerSource::Service);
        state.editing = None;
        state.step.clear_preview();
        cx.notify();
    }

    pub(super) fn argo_setup(&self, cx: &mut Context<Self>) -> Div {
        let state = &self.argo.connections;
        let choices = state.choices();
        let fields = state.fields();
        let tunnel = choices.uses_service();
        let source = group().children(
            [
                ("argo-discovered", "Service tunnel", true),
                ("argo-external", "External URL", false),
            ]
            .map(|(id, label, service)| {
                segment(service == tunnel)
                    .id(id)
                    .test_support()
                    .role(gpui_kit::Role::RadioButton)
                    .aria_label(label)
                    .aria_toggled(toggled(service == tunnel))
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let state = &mut this.argo.connections;
                        let choices = state.choices_mut();
                        choices.source = Some(if service {
                            ServerSource::Service
                        } else {
                            ServerSource::External
                        });
                        choices.services_open = false;
                        state.editing = None;
                        state.step.clear_preview();
                        cx.notify();
                    }))
            }),
        );
        let mut form = div().flex().flex_col().gap(px(10.)).min_w_0().child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(6.))
                .justify_between()
                .items_center()
                .child(ui::semibold(ui::sm("Server")))
                .child(source),
        );
        let services = state
            .servers
            .iter()
            .filter_map(|s| Some((s, connectable_endpoint(s)?)))
            .collect::<Vec<_>>();
        if services.is_empty() && state.discovery_error.is_none() {
            form = form.child(ui::muted(ui::xs(if state.discovery.is_some() {
                "Looking for Argo CD services…"
            } else {
                "No available Argo CD service. Enter an external URL."
            })));
        }
        if let Some(ArgoServerEndpoint::ServiceTunnel { scheme, .. }) = choices.tunnel() {
            let mut list = div()
                .min_w_0()
                .flex_1()
                .flex()
                .flex_col()
                .gap(px(5.))
                .child(ui::xs("Kubernetes service"));
            for (server, endpoint) in &services {
                let active = choices
                    .endpoint
                    .as_ref()
                    .is_some_and(|current| same_server(current, endpoint));
                if !active && !choices.services_open {
                    continue;
                }
                let endpoint = endpoint.clone();
                let label = super::profiles::endpoint_label(&endpoint);
                let many = services.len() > 1;
                list = list.child(
                    button(Variant::Outline, 30., false)
                        .min_w_0()
                        .justify_between()
                        .id(gpui_kit::SharedString::from(format!(
                            "argo-server:{}",
                            server.id
                        )))
                        .test_support()
                        .aria_label(label.clone())
                        .aria_toggled(toggled(active))
                        .child(
                            ui::xs(match &endpoint {
                                ArgoServerEndpoint::ServiceTunnel {
                                    namespace,
                                    service_name,
                                    service_port,
                                    ..
                                } => format!("{namespace}/{service_name}:{service_port}"),
                                _ => unreachable!("only tunnel endpoints are listed"),
                            })
                            .min_w_0()
                            .truncate(),
                        )
                        .when(many && active, |b| {
                            b.child(ui::icon("chevron-down", 14., Tokens::muted_foreground()))
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if active && many {
                                this.argo.connections.choices_mut().services_open ^= true;
                                cx.notify();
                            } else if !active {
                                this.choose_service(endpoint.clone(), window, cx);
                            }
                        })),
                );
                if !server.argo_labeled {
                    list = list.child(ui::xs("No Argo CD label").text_color(Tokens::destructive()));
                }
            }
            let protocol = div()
                .flex()
                .flex_col()
                .gap(px(5.))
                .child(ui::xs("Protocol"))
                .child(group().children(["https", "http"].map(|value| {
                    segment(value == scheme)
                        .id(gpui_kit::SharedString::from(format!(
                            "argo-protocol:{value}"
                        )))
                        .test_support()
                        .role(gpui_kit::Role::RadioButton)
                        .aria_toggled(toggled(value == scheme))
                        .child(value.to_uppercase())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(ArgoServerEndpoint::ServiceTunnel { scheme, .. }) =
                                this.argo.connections.choices_mut().endpoint.as_mut()
                            {
                                *scheme = value.into();
                            }
                            this.argo.connections.step.clear_preview();
                            cx.notify();
                        }))
                })));
            form = form.child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(12.))
                    .child(list.min_w(px(174.)))
                    .child(protocol),
            );
            if scheme == "http" {
                let warning = "HTTP sends credentials without TLS. Any pod behind this service can receive them.";
                form = form.child(ui::xs(warning).text_color(Tokens::destructive()));
            }
        } else if !tunnel {
            form = form.child(ui::xs("Argo CD server URL")).child(
                Input::new(&fields.url)
                    .id("argo-url")
                    .aria_label("Argo CD server URL"),
            );
        }
        if !tunnel || !services.is_empty() {
            form = form.child(
                div().flex().child(
                    button(Variant::Ghost, 24., false)
                        .id("argo-advanced")
                        .test_support()
                        .aria_label("Advanced")
                        .aria_toggled(toggled(choices.advanced))
                        .child(ui::icon(
                            if choices.advanced {
                                "chevron-down"
                            } else {
                                "chevron-right"
                            },
                            14.,
                            Tokens::muted_foreground(),
                        ))
                        .child(ui::muted(ui::xs("Advanced")))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.argo.connections.choices_mut().advanced ^= true;
                            cx.notify();
                        })),
                ),
            );
        }
        if tunnel && (choices.advanced || services.is_empty()) {
            for server in &state.servers {
                if let Some(reason) = &server.unavailable_reason {
                    let message = format!(
                        "{}/{}: {reason}",
                        server.namespace.as_deref().unwrap_or("unknown"),
                        server.name
                    );
                    form = form.child(
                        ui::muted(ui::xs(message.clone()))
                            .id(gpui_kit::SharedString::from(format!(
                                "argo-unavailable:{}",
                                server.id
                            )))
                            .test_support()
                            .aria_label(message),
                    );
                }
            }
        }
        if choices.advanced && choices.tunnel().is_some() {
            form = form
                .child(ui::xs("Root path"))
                .child(
                    Input::new(&fields.root_path)
                        .id("argo-root-path")
                        .aria_label("Root path"),
                )
                .child(ui::xs("TLS server name"))
                .child(
                    Input::new(&fields.tls_name)
                        .id("argo-tls-name")
                        .aria_label("TLS server name"),
                );
        } else if choices.advanced && !tunnel {
            form = form
                .child(ui::xs("Custom CA PEM (session only)"))
                .child(
                    div().id("argo-ca").test_support().child(
                        Textarea::new(&fields.ca)
                            .accessibility_id("argo-ca-input")
                            .aria_label("Custom CA PEM (session only)"),
                    ),
                )
                .child(
                    button(Variant::Ghost, 28., false)
                        .justify_start()
                        .id("argo-insecure")
                        .test_support()
                        .role(gpui_kit::Role::CheckBox)
                        .aria_label("Accept invalid TLS certificate for this session")
                        .aria_toggled(toggled(choices.insecure))
                        .child(checkbox(choices.insecure))
                        .child("Accept invalid TLS certificate for this session")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.argo.connections.choices_mut().insecure ^= true;
                            cx.notify();
                        })),
                );
        }
        if !tunnel && choices.insecure {
            form = form.child(
                ui::xs("Insecure session. Certificate validation is disabled and never saved.")
                    .id("argo-insecure-warning")
                    .test_support()
                    .aria_label("Certificate validation is disabled and never saved.")
                    .text_color(Tokens::destructive()),
            );
        }
        form = form.child(
            div()
                .border_t_1()
                .border_color(Tokens::border())
                .pt(px(12.))
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(6.))
                .child(ui::semibold(ui::sm("Authentication")))
                .child(group().children(["Token", "Local login"].map(|label| {
                    let local = label == "Local login";
                    segment(choices.local == local)
                        .id(gpui_kit::SharedString::from(format!("argo-auth:{label}")))
                        .test_support()
                        .role(gpui_kit::Role::RadioButton)
                        .aria_label(label)
                        .aria_toggled(toggled(choices.local == local))
                        .child(label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.argo.connections.choices_mut().local = local;
                            cx.notify();
                        }))
                }))),
        );
        if choices.local {
            form = form
                .child(ui::xs("Username"))
                .child(
                    Input::new(&fields.credential.username)
                        .id("argo-username")
                        .aria_label("Username"),
                )
                .child(ui::xs("Password"))
                .child(
                    Input::new(&fields.credential.password)
                        .id("argo-password")
                        .aria_label("Password"),
                );
        } else {
            form = form.child(ui::xs("Argo CD token")).child(
                Input::new(&fields.credential.token)
                    .id("argo-token")
                    .aria_label("Argo CD token"),
            );
        }
        form.child(
            div().flex().child(
                button(Variant::Ghost, 28., false)
                    .id("argo-remember")
                    .test_support()
                    .role(gpui_kit::Role::CheckBox)
                    .aria_label("Remember credential in native keyring")
                    .aria_toggled(toggled(choices.remember))
                    .child(checkbox(choices.remember))
                    .child("Remember credential in native keyring")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.argo.connections.choices_mut().remember ^= true;
                        cx.notify();
                    })),
            ),
        )
        .child(ui::muted(ui::xs(
            "Reconnects automatically when this workspace opens.",
        )))
    }
}
