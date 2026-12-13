//! `PortForwardTab.svelte`: `flex flex-col gap-3`, guarded target, port fields,
//! explicit Start, Service-only Save preset, and exact-target session cards.
use super::{
    Inspector,
    controls::{Variant, button},
    detail::{Detail, DetailTab},
    navigation_state::same_resource,
    port_forwards::{ActionFeedback, SessionAction},
    request::Fetch,
};
use crate::targets::TestSupportExt;
use crate::{theme::Tokens, ui};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{
    IndexPath,
    select::{SearchableVec, Select, SelectEvent, SelectState},
};
use gpui_kit::{AppContext, Context, Div, Entity, Window, div, prelude::*, px};
use kubecove_lib::models::{
    AppError, AppErrorKind, PortForwardRequest, PortForwardScheme, PortForwardSessionStatus,
    PortForwardSessionSummary, ResourceContainerPort, ResourceDetailsFull,
};

const PORTS_UNAVAILABLE: &str = "Pod port suggestions unavailable. Enter a port manually.";

fn port_scheme(port: &ResourceContainerPort) -> Option<PortForwardScheme> {
    match port.name.as_deref()?.split('-').next()? {
        "https" => Some(PortForwardScheme::Https),
        "http" => Some(PortForwardScheme::Http),
        _ => None,
    }
}

fn scheme_rank(port: &ResourceContainerPort) -> u8 {
    match port_scheme(port) {
        Some(PortForwardScheme::Https) => 2,
        Some(PortForwardScheme::Http) => 1,
        None => 0,
    }
}

// One TCP destination per number. Prefer HTTPS, then HTTP, then the first declaration.
fn pod_ports(ports: &[ResourceContainerPort]) -> Vec<&ResourceContainerPort> {
    let mut choices: Vec<&ResourceContainerPort> = Vec::new();
    for port in ports.iter().filter(|p| p.protocol == "TCP" && p.port > 0) {
        if let Some(current) = choices.iter_mut().find(|p| p.port == port.port) {
            if scheme_rank(port) > scheme_rank(current) {
                *current = port;
            }
        } else {
            choices.push(port);
        }
    }
    choices
}

pub(super) struct ForwardForm {
    pub remote: Entity<InputState>,
    pub local: Entity<InputState>,
    pub service_port: Option<Entity<SelectState<SearchableVec<gpui_kit::SharedString>>>>,
    pub(super) pod_ports: Fetch<(), AppError>,
    _subscriptions: Vec<gpui_kit::Subscription>,
}
impl ForwardForm {
    pub fn new(
        yaml: &str,
        service: bool,
        window: &mut Window,
        cx: &mut Context<Inspector>,
    ) -> Self {
        let ports: Vec<gpui_kit::SharedString> = if service {
            serde_yaml::from_str::<serde_json::Value>(yaml)
                .ok()
                .and_then(|v| {
                    v["spec"]["ports"].as_array().map(|ports| {
                        ports
                            .iter()
                            .filter(|p| p["protocol"].as_str().is_none_or(|p| p == "TCP"))
                            .filter_map(|p| p["port"].as_u64())
                            .collect::<Vec<_>>()
                    })
                })
                .map_or_default(|mut ports| {
                    ports.sort_unstable();
                    ports.dedup();
                    ports.into_iter().map(|p| p.to_string().into()).collect()
                })
        } else {
            Vec::new()
        };
        let port = ports.first().cloned().unwrap_or_default();
        let remote = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Remote port")
                .default_value(port)
        });
        let mut subscriptions = vec![cx.observe(&remote, |_, _, cx| cx.notify())];
        let service_port = (!ports.is_empty()).then(|| {
            let picker = cx.new(|cx| {
                SelectState::new(
                    SearchableVec::new(ports),
                    Some(IndexPath::new(0)),
                    window,
                    cx,
                )
            });
            let input = remote.clone();
            subscriptions.push(
                cx.subscribe_in(&picker, window, move |_, _, event, window, cx| {
                    if let SelectEvent::Confirm(Some(value)) = event {
                        input.update(cx, |input, cx| input.set_value(value.clone(), window, cx));
                    }
                    cx.notify();
                }),
            );
            picker
        });
        Self {
            remote,
            local: cx.new(|cx| InputState::new(window, cx).placeholder("auto")),
            service_port,
            pod_ports: Fetch::Idle,
            _subscriptions: subscriptions,
        }
    }

    fn remote_field(
        &self,
        ports: &[ResourceContainerPort],
        cx: &mut Context<Inspector>,
    ) -> gpui_kit::AnyElement {
        if let Some(picker) = &self.service_port {
            return Select::new(picker)
                .id("forward-service-port")
                .h(px(28.))
                .into_any_element();
        }
        let input = Input::new(&self.remote)
            .h(px(28.))
            .text_xs()
            .id("forward-remote")
            .aria_label("Remote port");
        let ports = pod_ports(ports);
        if ports.is_empty() {
            return input.into_any_element();
        }
        let input_value = self.remote.read(cx).value();
        let value = input_value.trim();
        let selected = value
            .parse::<u16>()
            .ok()
            .filter(|_| value.bytes().all(|b| b.is_ascii_digit()));
        let mut choices = div().flex().flex_wrap().gap(px(4.));
        for (index, port) in ports.into_iter().enumerate() {
            let label = match port.name.as_deref() {
                Some(name) if !name.is_empty() => {
                    format!("{} · {name} ({})", port.container, port.port)
                }
                _ => format!("{} ({})", port.container, port.port),
            };
            let remote = self.remote.clone();
            let number = port.port;
            choices = choices.child(
                button(
                    if selected == Some(number) {
                        Variant::Default
                    } else {
                        Variant::Outline
                    },
                    24.,
                    false,
                )
                .id(gpui_kit::SharedString::from(format!(
                    "forward-pod-port:{index}"
                )))
                .test_support()
                .aria_label(label.clone())
                .aria_selected(selected == Some(number))
                .child(ui::xs(label))
                .on_click(cx.listener(move |_, _, window, cx| {
                    remote.update(cx, |input, cx| {
                        input.set_value(number.to_string(), window, cx)
                    });
                })),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(input)
            .child(choices)
            .into_any_element()
    }
}

fn named_scheme(ports: &[ResourceContainerPort], remote: u16) -> Option<PortForwardScheme> {
    ports
        .iter()
        .filter(|port| port.port == remote && port.port > 0 && port.protocol == "TCP")
        .max_by_key(|port| scheme_rank(port))
        .and_then(port_scheme)
}

fn pod_browser_url(
    session: &PortForwardSessionSummary,
    ports: &[ResourceContainerPort],
) -> Option<String> {
    if session.target_kind != "Pod"
        || !matches!(
            session.status,
            PortForwardSessionStatus::Listening | PortForwardSessionStatus::Connected
        )
        || session.local_address != "127.0.0.1"
        || session.local_port == 0
    {
        return None;
    }
    let scheme = session
        .browser_scheme
        .or_else(|| named_scheme(ports, session.remote_port))
        .or_else(|| PortForwardScheme::from_port(session.remote_port))?;
    Some(format!(
        "{}://127.0.0.1:{}",
        scheme.as_str(),
        session.local_port
    ))
}

fn field(label: &str, input: impl IntoElement, help: &str) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(ui::medium(ui::xs(label.to_owned())).line_height(px(16.5)))
        .child(input)
        .child(ui::muted(ui::xs(help.to_owned())).line_height(px(18.)))
}

fn pod_uid(data: &ResourceDetailsFull) -> Option<&str> {
    let metadata = data.metadata["uid"].as_str();
    let summary = data.summary.uid.as_deref();
    if metadata.is_some() && summary.is_some() && metadata != summary {
        return None;
    }
    metadata.or(summary).filter(|uid| !uid.is_empty())
}

impl Inspector {
    /// Init containers can start or finish while another tab is open. Refresh
    /// only the suggestions, leaving the editor, inputs and other tabs intact.
    pub(super) fn refresh_pod_ports(&mut self, cx: &mut Context<Self>) {
        let Detail::Ready(detail) = &mut self.detail else {
            return;
        };
        let resource = &detail.data.summary;
        if resource.kind != "Pod" || resource.dynamic == Some(true) {
            return;
        }
        let read = self.backend.details(resource.clone());
        let read = self.timings.measure("get_resource_details", read);
        detail.forward.pod_ports = Fetch::start(cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                let Detail::Ready(detail) = &mut this.detail else {
                    return;
                };
                if detail.tab != DetailTab::Forward || !detail.forward.pod_ports.loading() {
                    return;
                }
                detail.forward.pod_ports = match result {
                    Ok(data)
                        if same_resource(&data.summary, &detail.data.summary)
                            && pod_uid(&data).is_some()
                            && pod_uid(&data) == pod_uid(&detail.data) =>
                    {
                        detail.data.container_ports = data.container_ports;
                        Fetch::Ready(())
                    }
                    Ok(_) => {
                        // A later read failure must not revive the previous Pod's scheme.
                        detail.data.container_ports.clear();
                        Fetch::Failed(AppError::new(
                            "Pod identity changed",
                            AppErrorKind::Validation,
                        ))
                    }
                    Err(error) => Fetch::Failed(error),
                };
                cx.notify();
            });
        }));
    }

    pub(super) fn forward_request(&self, cx: &gpui_kit::App) -> Result<PortForwardRequest, String> {
        let Detail::Ready(detail) = &self.detail else {
            return Err("Choose an exact target".into());
        };
        let resource = &detail.data.summary;
        let form = &detail.forward;
        // `parsePortForwardForm`: TCP's u16 range and the web's unprivileged local port rule.
        let label = if resource.kind == "Service" {
            "Service port"
        } else {
            "Pod port"
        };
        let remote = form.remote.read(cx).value();
        let remote = remote.trim();
        if remote.is_empty() {
            return Err(format!("{label} is required"));
        }
        if !remote.bytes().all(|b| b.is_ascii_digit()) {
            return Err(format!("{label} must be a number"));
        }
        let remote = remote
            .parse::<u16>()
            .ok()
            .filter(|p| *p > 0)
            .ok_or_else(|| format!("{label} must be between 1 and 65535"))?;
        let local = form.local.read(cx).value();
        let local = local.trim();
        let local = if local.is_empty() {
            None
        } else {
            if !local.bytes().all(|b| b.is_ascii_digit()) {
                return Err("Local port must be a number".into());
            }
            Some(
                local
                    .parse::<u16>()
                    .ok()
                    .filter(|p| *p >= 1024)
                    .ok_or("Local port must be between 1024 and 65535")?,
            )
        };
        let browser_scheme = if matches!(detail.forward.pod_ports, Fetch::Ready(()))
            && resource.kind == "Pod"
            && resource.dynamic != Some(true)
            && pod_uid(&detail.data).is_some()
        {
            named_scheme(&detail.data.container_ports, remote)
        } else {
            None
        };
        Ok(PortForwardRequest {
            browser_scheme: if resource.kind == "Pod" {
                browser_scheme.or_else(|| PortForwardScheme::from_port(remote))
            } else {
                None
            },
            cluster_context: resource.cluster.clone(),
            kubeconfig_env_var: self.session_env_var(),
            namespace: resource.namespace.clone().ok_or("Namespace required")?,
            target_kind: Some(resource.kind.clone()),
            target_name: Some(resource.name.clone()),
            pod_name: None,
            remote_port: remote.into(),
            local_port: local.map(i64::from),
        })
    }

    pub(super) fn forward_tab(&self, cx: &mut Context<Self>) -> Div {
        let Detail::Ready(detail) = &self.detail else {
            return div();
        };
        let resource = &detail.data.summary;
        let service = resource.kind == "Service";
        let ports_loading = detail.forward.pod_ports.loading();
        let start_disabled = self.sessions.action.running() || ports_loading;
        let known_ports: &[ResourceContainerPort] = if resource.kind == "Pod"
            && resource.dynamic != Some(true)
            && pod_uid(&detail.data).is_some()
        {
            &detail.data.container_ports
        } else {
            &[]
        };
        let ports = match detail.forward.pod_ports {
            Fetch::Idle | Fetch::Ready(()) => known_ports,
            _ => &[],
        };
        let sessions: Vec<_> = self.sessions.load.data().map_or_default(|sessions| {
            sessions
                .for_contexts(std::slice::from_ref(&resource.cluster))
                .0
                .into_iter()
                .filter(|s| {
                    s.target_kind == resource.kind
                        && s.target_name == resource.name
                        && Some(&s.namespace) == resource.namespace.as_ref()
                })
                .collect()
        });
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                ui::card()
                    .px(px(8.))
                    .py(px(6.))
                    .flex()
                    .flex_row()
                    .items_start()
                    .gap(px(6.))
                    .child(ui::icon("cable", 14., Tokens::foreground()).mt(px(2.)))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(ui::medium(ui::text("Guarded port-forward", 12., 19.5)))
                            .child(
                                ui::muted(ui::xs(format!(
                                    "Target: {}/{} ({})",
                                    resource.namespace.as_deref().unwrap_or_default(),
                                    resource.name,
                                    resource.kind
                                )))
                                .line_height(px(19.5)),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(16.))
                    .child(field(
                        if service { "Service port" } else { "Pod port" },
                        detail.forward.remote_field(ports, cx),
                        if detail.forward.service_port.is_some() {
                            "TCP ports parsed from Service YAML."
                        } else {
                            "Remote TCP port to forward."
                        },
                    ))
                    .when(
                        matches!(detail.forward.pod_ports, Fetch::Failed(_)),
                        |fields| {
                            let message = PORTS_UNAVAILABLE;
                            fields.child(
                                div()
                                    .id("forward-ports-unavailable")
                                    .test_support()
                                    .aria_label(message.to_owned())
                                    .child(ui::muted(ui::xs(message.to_owned()))),
                            )
                        },
                    )
                    .child(field(
                        "Local port",
                        Input::new(&detail.forward.local)
                            .h(px(28.))
                            .text_xs()
                            .id("forward-local")
                            .aria_label("Local port"),
                        "Leave blank for automatic selection or enter 1024 to 65535.",
                    )),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        button(Variant::Default, 28., start_disabled)
                            .id("forward-start")
                            .test_support()
                            .aria_label("Start")
                            .aria_description(if start_disabled {
                                "disabled"
                            } else {
                                "enabled"
                            })
                            .child(ui::icon("play", 14., Tokens::primary_foreground()))
                            .child(ui::xs(if self.sessions.action.running() {
                                "Starting..."
                            } else {
                                "Start"
                            }))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                // A validation failure must not replace the running guard.
                                if this.sessions.action.running() || ports_loading {
                                    return;
                                }
                                match this.forward_request(cx) {
                                    Ok(request) => this.start_forward_request(request, window, cx),
                                    Err(e) => {
                                        this.sessions.action =
                                            SessionAction::Done(ActionFeedback::Failed(e));
                                        cx.notify();
                                    }
                                }
                            })),
                    )
                    .when(service, |row| {
                        row.child(
                            button(Variant::Outline, 28., self.sessions.action.running())
                                .id("forward-save")
                                .test_support()
                                .child(ui::xs("Save preset"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    // The preset notice shares the action state,
                                    // so a save would clear the running guard.
                                    if !this.sessions.action.running() {
                                        this.save_forward_preset(cx);
                                    }
                                })),
                        )
                    })
                    .child(ui::muted(ui::xs(if ports_loading {
                        "Loading Pod ports…"
                    } else {
                        "Local URL appears after session starts."
                    }))),
            )
            .when_some(
                self.sessions.action.failure().map(str::to_owned),
                |body, error| {
                    body.child(
                        div()
                            .id("forward-error")
                            .test_support()
                            .aria_label(error.clone())
                            .child(ui::xs(error).text_color(Tokens::destructive())),
                    )
                },
            )
            .when_some(
                self.sessions.action.info().map(str::to_owned),
                |body, message| body.child(preset_notice(message)),
            )
            .child(ui::muted(ui::semibold(ui::xs("ACTIVE PORT-FORWARDS"))))
            .when(sessions.is_empty(), |body| {
                body.child(
                    ui::card()
                        .min_h(px(96.))
                        .flex()
                        .flex_col()
                        .justify_center()
                        .items_center()
                        .gap(px(6.))
                        .child(ui::medium(ui::sm("No port-forwards")))
                        .child(ui::muted(ui::xs(
                            "Start a guarded session for this target.",
                        ))),
                )
            })
            .children(
                sessions
                    .into_iter()
                    .map(|s| self.forward_card(s, pod_browser_url(s, known_ports), cx)),
            )
    }
}

/// The neutral `Alert` titled "Service preset" that `PortForwardTab.svelte` shows after a save.
fn preset_notice(message: String) -> impl IntoElement {
    const TITLE: &str = "Service preset";
    div()
        .id("forward-notice")
        .test_support()
        .aria_label(message.clone())
        .aria_description(TITLE)
        .px(px(8.))
        .py(px(6.))
        .rounded(px(10.))
        .border_1()
        .border_color(Tokens::border())
        .bg(Tokens::card())
        .child(ui::medium(ui::xs(TITLE)))
        .child(ui::muted(ui::xs(message)))
}
