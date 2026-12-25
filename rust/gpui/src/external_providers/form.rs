//! The "Add provider" form. It checks only what it needs to build a request. Rust validates the
//! endpoint and stores the credential.

use super::controls::{alert, note, radio_group};
use crate::inspector::Inspector;
use crate::inspector::controls::{Variant, button};
use crate::targets::TestSupportExt;
use crate::ui;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::{
    AppContext, Context, Div, Entity, Role, SharedString, Subscription, Window, div, prelude::*, px,
};
use kubecove_lib::models::{
    ExternalProviderAuth, ExternalProviderEndpoint, ExternalProviderKind,
    ExternalProviderSaveRequest,
};
use std::collections::BTreeMap;

/// The choices and texts of the form, without the secret.
#[derive(Clone)]
struct Draft {
    kind: ExternalProviderKind,
    /// A direct URL instead of a Kubernetes Service.
    direct: bool,
    https: bool,
    auth: ExternalProviderAuth,
    name: String,
    namespace: String,
    service: String,
    port: String,
    path_prefix: String,
    url: String,
    username: String,
    labels: String,
}

impl Default for Draft {
    fn default() -> Self {
        Self {
            kind: ExternalProviderKind::Prometheus,
            direct: false,
            https: false,
            auth: ExternalProviderAuth::None,
            name: String::new(),
            namespace: String::new(),
            service: String::new(),
            port: String::new(),
            path_prefix: String::new(),
            url: String::new(),
            username: String::new(),
            labels: String::new(),
        }
    }
}

/// `cluster=dev, region=eu`.
fn cluster_labels(text: &str) -> Result<BTreeMap<String, String>, &'static str> {
    const FORMAT: &str = "Enter cluster labels as name=value, separated by commas.";
    text.split(',')
        .map(str::trim)
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (name, value) = pair.split_once('=').ok_or(FORMAT)?;
            let (name, value) = (name.trim(), value.trim());
            let valid = name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
            if !valid || value.is_empty() {
                return Err(FORMAT);
            }
            Ok((name.to_owned(), value.to_owned()))
        })
        .collect()
}

/// What follows `http://` or `https://`, when that is not empty.
fn scheme_rest(url: &str) -> Option<&str> {
    let (scheme, rest) = url.split_once("://")?;
    let known = scheme.eq_ignore_ascii_case("https") || scheme.eq_ignore_ascii_case("http");
    (known && !rest.is_empty()).then_some(rest)
}

impl Draft {
    fn endpoint(&self) -> Result<ExternalProviderEndpoint, &'static str> {
        if self.direct {
            let url = self.url.trim();
            let rest = scheme_rest(url).ok_or("Enter an http or https URL.")?;
            let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
            // It would be stored and shown as part of the address.
            if host.contains('@') {
                return Err("Remove the credential from the URL and choose a sign-in.");
            }
            return Ok(ExternalProviderEndpoint::Url {
                base_url: url.to_owned(),
            });
        }
        let (namespace, service) = (self.namespace.trim(), self.service.trim());
        if namespace.is_empty() || service.is_empty() {
            return Err("Enter the namespace and the name of the Service.");
        }
        let port = self
            .port
            .trim()
            .parse::<u16>()
            .ok()
            .filter(|port| *port != 0)
            .ok_or("Enter a port from 1 to 65535.")?;
        Ok(ExternalProviderEndpoint::ServiceProxy {
            namespace: namespace.to_owned(),
            service: service.to_owned(),
            port,
            scheme: if self.https { "https" } else { "http" }.to_owned(),
            path_prefix: self.path_prefix.trim().to_owned(),
        })
    }

    /// The API server reads the `Authorization` header itself, so a Service cannot have a sign-in.
    fn auth(&self) -> ExternalProviderAuth {
        if self.direct {
            self.auth
        } else {
            ExternalProviderAuth::None
        }
    }

    fn request(
        &self,
        context: &str,
        kubeconfig_env_var: Option<String>,
        secret: String,
    ) -> Result<ExternalProviderSaveRequest, &'static str> {
        let name = self.name.trim();
        if name.is_empty() {
            return Err("Enter a name.");
        }
        let auth = self.auth();
        let username = match auth {
            ExternalProviderAuth::Basic if self.username.trim().is_empty() => {
                return Err("Enter the username.");
            }
            ExternalProviderAuth::Basic => Some(self.username.trim().to_owned()),
            _ => None,
        };
        let secret = match auth {
            ExternalProviderAuth::None => None,
            ExternalProviderAuth::BearerToken if secret.is_empty() => {
                return Err("Enter the token.");
            }
            ExternalProviderAuth::Basic if secret.is_empty() => {
                return Err("Enter the password.");
            }
            _ => Some(secret),
        };
        Ok(ExternalProviderSaveRequest {
            id: None,
            name: name.to_owned(),
            kind: self.kind,
            cluster_context: context.to_owned(),
            endpoint: self.endpoint()?,
            auth,
            username,
            secret,
            cluster_labels: cluster_labels(&self.labels)?,
            kubeconfig_env_var,
        })
    }
}

pub(super) struct Form {
    /// The choices. Its texts stay empty: the inputs hold them.
    choices: Draft,
    name: Entity<InputState>,
    namespace: Entity<InputState>,
    service: Entity<InputState>,
    port: Entity<InputState>,
    path_prefix: Entity<InputState>,
    url: Entity<InputState>,
    username: Entity<InputState>,
    secret: Entity<InputState>,
    labels: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
}

impl Form {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Inspector>) -> Self {
        let mut subscriptions = Vec::new();
        let mut input = |placeholder: &'static str, masked: bool| {
            let input = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(placeholder)
                    .masked(masked)
            });
            subscriptions.push(cx.subscribe_in(
                &input,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::Change => cx.notify(),
                    InputEvent::PressEnter { .. } => this.save_external_provider(window, cx),
                    _ => {}
                },
            ));
            input
        };
        Self {
            choices: Draft::default(),
            name: input("", false),
            namespace: input("", false),
            service: input("", false),
            port: input("", false),
            path_prefix: input("/prometheus", false),
            url: input("https://prometheus.example.com", false),
            username: input("", false),
            secret: input("", true),
            labels: input("cluster=dev, region=eu", false),
            _subscriptions: subscriptions,
        }
    }

    pub(super) fn focus(&self, window: &mut Window, cx: &mut Context<Inspector>) {
        self.name.update(cx, |input, cx| input.focus(window, cx));
    }

    fn draft(&self, cx: &Context<Inspector>) -> Draft {
        let text = |input: &Entity<InputState>| input.read(cx).value().to_string();
        Draft {
            name: text(&self.name),
            namespace: text(&self.namespace),
            service: text(&self.service),
            port: text(&self.port),
            path_prefix: text(&self.path_prefix),
            url: text(&self.url),
            username: text(&self.username),
            labels: text(&self.labels),
            ..self.choices.clone()
        }
    }

    pub(super) fn request(
        &self,
        context: &str,
        kubeconfig_env_var: Option<String>,
        cx: &Context<Inspector>,
    ) -> Result<ExternalProviderSaveRequest, &'static str> {
        let secret = self.secret.read(cx).value().to_string();
        self.draft(cx).request(context, kubeconfig_env_var, secret)
    }

    pub(super) fn clear_secret(&self, window: &mut Window, cx: &mut Context<Inspector>) {
        self.secret
            .update(cx, |input, cx| input.set_value("", window, cx));
    }
}

/// `Service monitoring/prometheus-operated:9090 over http at /prometheus`, or the URL.
pub(super) fn endpoint_text(endpoint: &ExternalProviderEndpoint) -> String {
    match endpoint {
        ExternalProviderEndpoint::ServiceProxy {
            namespace,
            service,
            port,
            scheme,
            path_prefix,
        } => {
            let address = format!("Service {namespace}/{service}:{port} over {scheme}");
            if path_prefix.is_empty() {
                address
            } else {
                format!("{address} at {path_prefix}")
            }
        }
        ExternalProviderEndpoint::Url { base_url } => base_url.clone(),
    }
}

fn field(label: &'static str, input: &Entity<InputState>, disabled: bool) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w(px(160.))
        .gap(px(6.))
        .child(ui::medium(ui::xs(label)))
        .child(
            Input::new(input)
                .id(SharedString::from(format!(
                    "metrics-provider-field:{label}"
                )))
                .aria_label(label)
                .disabled(disabled)
                .text_xs()
                .h_7(),
        )
}

fn fields(items: Vec<Div>) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_end()
        .gap(px(12.))
        .children(items)
}

impl Inspector {
    /// One labeled radio group that sets a choice of the form.
    fn provider_option<T: Clone + PartialEq + 'static>(
        &self,
        label: &'static str,
        options: Vec<(T, &'static str)>,
        active: &T,
        set: fn(&mut Draft, T),
        cx: &mut Context<Self>,
    ) -> Div {
        let options = options
            .into_iter()
            .map(|(value, name)| (value, name.into()))
            .collect();
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(ui::medium(ui::xs(label)))
            .child(radio_group(
                &format!("metrics-provider-option:{label}"),
                label,
                options,
                active,
                move |this, value, window, cx| {
                    let Some(form) = &mut this.settings.external_providers.form else {
                        return;
                    };
                    let auth = form.choices.auth();
                    set(&mut form.choices, value);
                    // A token is not a password, and a hidden field must not send one.
                    if form.choices.auth() != auth {
                        form.clear_secret(window, cx);
                    }
                    cx.notify();
                },
                cx,
            ))
    }

    pub(super) fn external_provider_form(
        &self,
        form: &Form,
        url_allowed: bool,
        busy: bool,
        failure: Option<String>,
        cx: &mut Context<Self>,
    ) -> Div {
        let draft = form.draft(cx);
        let auth = draft.auth();
        let mut connections = vec![(false, "Kubernetes Service")];
        if url_allowed {
            connections.push((true, "URL"));
        }
        let target = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .when(draft.direct, |target| {
                target
                    .child(fields(vec![field("URL", &form.url, busy)]))
                    .child(self.provider_option(
                        "Sign-in",
                        vec![
                            (ExternalProviderAuth::None, "None"),
                            (ExternalProviderAuth::BearerToken, "Token"),
                            (ExternalProviderAuth::Basic, "Password"),
                        ],
                        &draft.auth,
                        |draft, auth| draft.auth = auth,
                        cx,
                    ))
            })
            .when(!draft.direct, |target| {
                target
                    .child(fields(vec![
                        field("Namespace", &form.namespace, busy),
                        field("Service", &form.service, busy),
                        field("Port", &form.port, busy),
                    ]))
                    .child(
                        fields(vec![field("Path prefix", &form.path_prefix, busy)]).child(
                            self.provider_option(
                                "Scheme",
                                vec![(false, "http"), (true, "https")],
                                &draft.https,
                                |draft, https| draft.https = https,
                                cx,
                            ),
                        ),
                    )
                    .child(note(
                        "metrics-provider-proxy-note",
                        "Reached through the Kubernetes API with your own access. It needs get on services/proxy.",
                    ))
            });
        let sign_in = match auth {
            ExternalProviderAuth::None => None,
            ExternalProviderAuth::BearerToken => {
                Some(fields(vec![field("Token", &form.secret, busy)]))
            }
            ExternalProviderAuth::Basic => Some(fields(vec![
                field("Username", &form.username, busy),
                field("Password", &form.secret, busy),
            ])),
        };
        let secret_note = (auth != ExternalProviderAuth::None).then(|| {
            let plain = draft.url.trim().to_ascii_lowercase().starts_with("http:");
            let warning = if plain {
                " This URL uses http, so it is sent unencrypted."
            } else {
                ""
            };
            note(
                "metrics-provider-secret-note",
                format!("Sent once and never shown again.{warning}"),
            )
        });
        let endpoint = draft.endpoint();
        let summary = format!(
            "Saves for {}: {}",
            self.settings.external_providers.context,
            endpoint
                .as_ref()
                .map_or_else(|_| "no complete address yet".to_owned(), endpoint_text),
        );
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .pt(px(12.))
            .border_t_1()
            .border_color(crate::theme::Tokens::border())
            .child(ui::semibold(ui::xs("Add provider")))
            .child(
                fields(vec![field("Name", &form.name, busy)]).child(self.provider_option(
                    "Type",
                    vec![
                        (ExternalProviderKind::Prometheus, "Prometheus"),
                        (ExternalProviderKind::OpenCost, "OpenCost"),
                    ],
                    &draft.kind,
                    |draft, kind| draft.kind = kind,
                    cx,
                )),
            )
            .child(self.provider_option(
                "Connection",
                connections,
                &draft.direct,
                |draft, direct| draft.direct = direct,
                cx,
            ))
            .child(target)
            .children(sign_in)
            .children(secret_note)
            .child(fields(vec![field("Cluster labels", &form.labels, busy)]))
            .child(note(
                "metrics-provider-labels-note",
                "Only for a provider that holds several clusters.",
            ))
            .child(note("metrics-provider-draft", summary))
            .children(failure.map(|failure| alert("metrics-provider-form-error", failure)))
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(
                        button(Variant::Default, 28., busy)
                            .child("Save provider")
                            .id("metrics-provider-save")
                            .test_support()
                            .role(Role::Button)
                            .aria_label("Save provider")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.save_external_provider(window, cx);
                            })),
                    )
                    .child(
                        button(Variant::Outline, 28., busy)
                            .child("Cancel")
                            .id("metrics-provider-cancel")
                            .test_support()
                            .role(Role::Button)
                            .aria_label("Cancel")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.cancel_external_provider(window, cx);
                            })),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn service() -> Draft {
        Draft {
            name: " Lab ".into(),
            namespace: "monitoring".into(),
            service: "prometheus".into(),
            port: "9090".into(),
            ..Draft::default()
        }
    }

    #[test]
    fn a_service_never_carries_a_credential() {
        let draft = Draft {
            auth: ExternalProviderAuth::BearerToken,
            ..service()
        };
        let request = draft
            .request("dev", None, "left over".into())
            .expect("valid");
        assert_eq!(request.auth, ExternalProviderAuth::None);
        assert_eq!(request.secret, None);
        assert_eq!(request.name, "Lab");
        assert_eq!(
            endpoint_text(&request.endpoint),
            "Service monitoring/prometheus:9090 over http"
        );
    }

    #[test]
    fn a_sign_in_needs_its_credential() {
        let draft = Draft {
            direct: true,
            url: "https://metrics.example.test".into(),
            auth: ExternalProviderAuth::Basic,
            username: "reader".into(),
            ..service()
        };
        assert_eq!(
            draft.request("dev", None, String::new()).err(),
            Some("Enter the password.")
        );
        let request = draft.request("dev", None, "secret".into()).expect("valid");
        assert_eq!(request.secret.as_deref(), Some("secret"));
        assert_eq!(request.username.as_deref(), Some("reader"));
    }

    #[test]
    fn a_url_never_holds_a_credential() {
        let endpoint = |url: &str| {
            Draft {
                direct: true,
                url: url.into(),
                ..service()
            }
            .endpoint()
            .is_ok()
        };
        assert!(endpoint("https://metrics.example.test/a@b"));
        assert!(!endpoint("https://user:pass@metrics.example.test"));
        assert!(!endpoint("ftp://metrics.example.test"));
        assert!(!endpoint("https://"));
    }

    #[test]
    fn labels_and_ports_are_read_strictly() {
        let labels = cluster_labels("cluster=dev, region = eu,").expect("valid");
        assert_eq!(labels["cluster"], "dev");
        assert_eq!(labels["region"], "eu");
        assert!(cluster_labels("cluster").is_err());
        assert!(cluster_labels("bad-name=x").is_err());
        for port in ["", "0", "70000", "http"] {
            let draft = Draft {
                port: port.into(),
                ..service()
            };
            assert!(draft.endpoint().is_err(), "{port}");
        }
    }
}
