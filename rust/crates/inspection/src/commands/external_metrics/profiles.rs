//! What a provider profile may contain. The operator's file passes the same checks as a request.

use crate::commands::helpers::validate_path_segment;
use crate::models::{
    AppError, AppErrorKind, ExternalProviderAuth, ExternalProviderEndpoint, ExternalProviderKind,
    ExternalProviderProfile,
};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

const MAX_NAME: usize = 80;
const MAX_LABELS: usize = 10;
const MAX_LABEL_VALUE: usize = 200;
pub(super) const MAX_SECRET: usize = 8 * 1024;

/// Labels that name the target. A profile that could set them would leave the request's scope.
const SCOPE_LABELS: &[&str] = &[
    "namespace",
    "pod",
    "container",
    "exported_namespace",
    "exported_pod",
    "exported_container",
    "cpu",
    "reason",
];

/// One provider as the settings file holds it. It never contains a credential.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct StoredProvider {
    pub id: String,
    pub name: String,
    pub kind: ExternalProviderKind,
    pub cluster_context: String,
    /// The kubeconfig source the desktop user saved it for. An operator can leave it out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_key: Option<String>,
    pub endpoint: ExternalProviderEndpoint,
    #[serde(default)]
    pub auth: ExternalProviderAuth,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    /// A file on the host that holds the token or password. Only the file's owner writes this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential_file: Option<PathBuf>,
    #[serde(default)]
    pub credential_stored: bool,
    #[serde(default)]
    pub cluster_labels: BTreeMap<String, String>,
}

impl StoredProvider {
    pub fn belongs_to(&self, cluster_context: &str, source_key: &str) -> bool {
        self.cluster_context == cluster_context
            && self
                .source_key
                .as_deref()
                .is_none_or(|key| key == source_key)
    }

    /// Names the credential by everything it is sent to, so that it can never follow a changed
    /// endpoint or username.
    pub fn credential_id(&self) -> String {
        let origin = match &self.endpoint {
            ExternalProviderEndpoint::Url { base_url } => origin(base_url),
            ExternalProviderEndpoint::ServiceProxy { .. } => String::new(),
        };
        format!(
            "{}|{:?}|{origin}|{}",
            self.id,
            self.auth,
            self.username.as_deref().unwrap_or_default()
        )
    }

    /// The profile a client sees. `managed` hides the path of an operator's URL.
    pub fn profile(&self, managed: bool) -> ExternalProviderProfile {
        let endpoint = match &self.endpoint {
            ExternalProviderEndpoint::Url { base_url } if managed => {
                ExternalProviderEndpoint::Url {
                    base_url: origin(base_url),
                }
            }
            endpoint => endpoint.clone(),
        };
        ExternalProviderProfile {
            id: self.id.clone(),
            name: self.name.clone(),
            kind: self.kind,
            cluster_context: self.cluster_context.clone(),
            endpoint,
            auth: self.auth,
            credential_stored: self.credential_stored || self.credential_file.is_some(),
            cluster_labels: self.cluster_labels.clone(),
            managed,
        }
    }

    pub fn validate(&self) -> Result<(), AppError> {
        if self.id.is_empty() || self.id.chars().any(char::is_control) {
            return Err(invalid("A provider needs an ID."));
        }
        if self.name.trim().is_empty()
            || self.name.chars().count() > MAX_NAME
            || self.name.chars().any(char::is_control)
        {
            return Err(invalid("Enter a name of at most 80 characters."));
        }
        if self.cluster_context.is_empty() {
            return Err(invalid("A provider belongs to a cluster context."));
        }
        self.validate_labels()?;
        match &self.endpoint {
            ExternalProviderEndpoint::ServiceProxy {
                namespace,
                service,
                port,
                scheme,
                path_prefix,
            } => {
                validate_path_segment(namespace, "namespace")?;
                validate_path_segment(service, "Service")?;
                if service.contains(':') {
                    return Err(invalid("The Service name cannot contain a colon."));
                }
                if *port == 0 {
                    return Err(invalid("Enter a port from 1 to 65535."));
                }
                if !matches!(scheme.as_str(), "http" | "https") {
                    return Err(invalid("The scheme is http or https."));
                }
                validate_prefix(path_prefix)?;
                // The API server consumes the Authorization header, so it would never arrive.
                if self.auth != ExternalProviderAuth::None {
                    return Err(invalid(
                        "A provider behind the Kubernetes Service proxy cannot have its own credential.",
                    ));
                }
            }
            ExternalProviderEndpoint::Url { base_url } => {
                let url = parse_url(base_url)?;
                if self.auth != ExternalProviderAuth::None
                    && url.scheme() != "https"
                    && !is_loopback(&url)
                {
                    return Err(invalid("A credential is sent over https only."));
                }
            }
        }
        match (self.auth, self.username.as_deref()) {
            (ExternalProviderAuth::Basic, Some(name))
                if !name.is_empty() && !name.contains(|c: char| c == ':' || c.is_control()) => {}
            (ExternalProviderAuth::Basic, _) => {
                return Err(invalid("Enter a username without a colon."));
            }
            _ => {}
        }
        Ok(())
    }

    fn validate_labels(&self) -> Result<(), AppError> {
        if self.cluster_labels.len() > MAX_LABELS {
            return Err(invalid("A provider has at most 10 cluster labels."));
        }
        for (name, value) in &self.cluster_labels {
            if !is_label_name(name) || SCOPE_LABELS.contains(&name.as_str()) {
                return Err(invalid(format!("{name:?} cannot be a cluster label.")));
            }
            if value.is_empty() || value.len() > MAX_LABEL_VALUE {
                return Err(invalid(format!("Enter a value for the label {name}.")));
            }
        }
        if self.kind == ExternalProviderKind::OpenCost
            && self.cluster_labels.keys().any(|name| name != "cluster")
        {
            return Err(invalid("OpenCost knows only the label \"cluster\"."));
        }
        Ok(())
    }
}

pub(super) fn invalid(message: impl Into<String>) -> AppError {
    AppError::new(message, AppErrorKind::Validation)
}

fn is_label_name(name: &str) -> bool {
    !name.starts_with("__")
        && name
            .chars()
            .next()
            .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn validate_prefix(prefix: &str) -> Result<(), AppError> {
    let safe = prefix
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '-' | '_' | '.' | '~'));
    let climbs = prefix.split('/').any(|part| part == "." || part == "..");
    if !prefix.is_empty() && (!prefix.starts_with('/') || !safe || climbs) {
        return Err(invalid(
            "The path prefix starts with / and has no .. in it.",
        ));
    }
    Ok(())
}

pub(super) fn parse_url(value: &str) -> Result<Url, AppError> {
    let url = Url::parse(value.trim()).map_err(|_| invalid("Enter a complete URL."))?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return Err(invalid("Enter an http or https URL."));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(invalid(
            "Enter the credential in its own field, not in the URL.",
        ));
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err(invalid("The URL cannot have a query or a fragment."));
    }
    Ok(url)
}

fn origin(base_url: &str) -> String {
    parse_url(base_url).map_or_else(|_| String::new(), |url| url.origin().ascii_serialization())
}

pub(super) fn is_loopback(url: &Url) -> bool {
    url.host_str().is_some_and(|host| {
        host == "localhost"
            || host
                .trim_matches(['[', ']'])
                .parse::<std::net::IpAddr>()
                .is_ok_and(|address| address.is_loopback())
    })
}
