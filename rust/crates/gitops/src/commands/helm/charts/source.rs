//! An approved chart source and its credentials.
use super::address::is_public;
use super::failure::{Failure, invalid};
use super::http::literal_address;
use crate::models::{AppError, HelmChartSource, HelmChartSourceApproval, HelmChartSourceKind};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use reqwest::Url;
use reqwest::header::HeaderValue;

const MAX_NAME: usize = 100;
const MAX_URL: usize = 2_048;
const MAX_USERNAME: usize = 512;
const MAX_PASSWORD: usize = 16 * 1024;
const MAX_REPOSITORY: usize = 255;

/// It has no `Debug`, because it holds a credential.
pub(super) struct Source {
    pub(super) id: String,
    pub(super) name: String,
    pub(super) kind: HelmChartSourceKind,
    /// The address the user sees, without a slash at the end.
    pub(super) shown_url: String,
    /// The `https` address that requests start from. For a repository it ends with a slash.
    pub(super) base: Url,
    /// The path of a registry in front of the chart name. Empty for a repository.
    pub(super) prefix: String,
    /// A complete `Basic` header value, marked as sensitive.
    pub(super) authorization: Option<HeaderValue>,
}

impl Source {
    pub(super) fn new(
        id: String,
        request: HelmChartSourceApproval,
        guarded: bool,
    ) -> Result<Self, AppError> {
        let name = request.name.trim();
        if name.is_empty() || name.chars().count() > MAX_NAME || name.contains(char::is_control) {
            return Err(invalid("Enter a source name of at most 100 characters."));
        }
        let address = request.url.trim();
        if address.len() > MAX_URL {
            return Err(invalid("The source address is too long."));
        }
        let authorization = authorization(request.username, request.password)?;

        let lower = address.to_ascii_lowercase();
        let (kind, base, shown_url, prefix) = if lower.starts_with("oci://") {
            let (base, prefix) = registry_address(&address["oci://".len()..])?;
            let shown = shown_registry(&base, &prefix);
            (
                HelmChartSourceKind::Registry,
                registry_api(base)?,
                shown,
                prefix,
            )
        } else if lower.starts_with("https://") {
            let base = repository_address(address)?;
            let shown = base.as_str().trim_end_matches('/').to_owned();
            (HelmChartSourceKind::Repository, base, shown, String::new())
        } else {
            return Err(invalid(
                "Enter an https:// repository or an oci:// registry.",
            ));
        };
        let literal = base.host_str().and_then(literal_address);
        if guarded && literal.is_some_and(|address| !is_public(address)) {
            return Err(Failure::PrivateAddress.error(name));
        }
        Ok(Self {
            id,
            name: name.to_owned(),
            kind,
            shown_url,
            base,
            prefix,
            authorization,
        })
    }

    pub(super) fn origin(&self) -> String {
        origin(&self.base)
    }

    pub(super) fn model(&self) -> HelmChartSource {
        HelmChartSource {
            id: self.id.clone(),
            name: self.name.clone(),
            kind: self.kind,
            url: self.shown_url.clone(),
            has_credentials: self.authorization.is_some(),
        }
    }
}

pub(super) fn origin(url: &Url) -> String {
    url.origin().ascii_serialization()
}

fn plain_https(address: &str) -> Result<Url, AppError> {
    let url = Url::parse(address).map_err(|_| invalid("Enter a complete source address."))?;
    if url.host_str().is_none() {
        return Err(invalid("Enter a complete source address."));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(invalid(
            "Enter the credentials in their own fields, not in the address.",
        ));
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err(invalid(
            "The source address cannot have a query or a fragment.",
        ));
    }
    Ok(url)
}

fn repository_address(address: &str) -> Result<Url, AppError> {
    let mut url = plain_https(address)?;
    let path = url.path();
    let path = path.strip_suffix("/index.yaml").unwrap_or(path);
    let path = format!("{}/", path.trim_end_matches('/'));
    url.set_path(&path);
    Ok(url)
}

/// Splits `host[:port]/path`. The host goes through the parser for https, which normalizes it.
fn registry_address(address: &str) -> Result<(Url, String), AppError> {
    let mut url = plain_https(&format!("https://{address}"))?;
    let prefix = url.path().trim_matches('/').to_owned();
    if !prefix.is_empty() && !is_repository_path(&prefix) {
        return Err(invalid(
            "Enter a registry address such as oci://registry.example.com/charts, without a tag.",
        ));
    }
    url.set_path("/");
    Ok((url, prefix))
}

fn shown_registry(base: &Url, prefix: &str) -> String {
    let authority = base.authority();
    if prefix.is_empty() {
        format!("oci://{authority}")
    } else {
        format!("oci://{authority}/{prefix}")
    }
}

/// Docker Hub's API is not at the name that everyone uses for it.
fn registry_api(mut base: Url) -> Result<Url, AppError> {
    if matches!(base.host_str(), Some("docker.io" | "index.docker.io")) {
        base.set_host(Some("registry-1.docker.io"))
            .map_err(|_| invalid("Enter a complete source address."))?;
    }
    Ok(base)
}

/// The host and repository path in the `oci://host/path:tag` that a chart index can hold, with the
/// tag when it has one.
pub(super) fn registry_reference(
    reference: &str,
) -> Result<(Url, String, Option<String>), Failure> {
    const UNREADABLE: Failure = Failure::Unreadable("The chart's registry address is not valid.");
    let address = reference.strip_prefix("oci://").ok_or(UNREADABLE)?;
    let (host, path) = address.split_once('/').ok_or(UNREADABLE)?;
    let (path, tag) = match path.split_once(':') {
        Some((path, tag)) => (path, Some(tag.to_owned())),
        None => (path, None),
    };
    if !is_repository_path(path) {
        return Err(UNREADABLE);
    }
    let base = plain_https(&format!("https://{host}/"))
        .and_then(registry_api)
        .map_err(|_| UNREADABLE)?;
    Ok((base, path.to_owned(), tag))
}

/// The repository name grammar of the OCI distribution specification, slightly wider.
pub(super) fn is_repository_path(path: &str) -> bool {
    let component = |part: &str| {
        let bytes = part.as_bytes();
        let edge = |byte: Option<&u8>| {
            byte.is_some_and(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
        };
        edge(bytes.first())
            && edge(bytes.last())
            && !part.contains("..")
            && bytes.iter().all(|byte| {
                byte.is_ascii_lowercase()
                    || byte.is_ascii_digit()
                    || matches!(byte, b'.' | b'_' | b'-')
            })
    };
    path.len() <= MAX_REPOSITORY && path.split('/').all(component)
}

fn authorization(
    username: Option<String>,
    password: Option<String>,
) -> Result<Option<HeaderValue>, AppError> {
    let username = username.unwrap_or_default();
    let password = password.unwrap_or_default();
    if username.is_empty() && password.is_empty() {
        return Ok(None);
    }
    if username.is_empty() || password.is_empty() {
        return Err(invalid("Enter both a username and a password, or neither."));
    }
    let too_long = username.len() > MAX_USERNAME || password.len() > MAX_PASSWORD;
    if too_long || username.contains(':') || has_control(&username) || has_control(&password) {
        return Err(invalid("Enter a valid username and password."));
    }
    if is_cluster_token(&password) {
        return Err(invalid(
            "This is a cluster credential. Enter the credentials of the chart registry.",
        ));
    }
    let encoded = STANDARD.encode(format!("{username}:{password}"));
    let mut value = HeaderValue::from_str(&format!("Basic {encoded}"))
        .map_err(|_| invalid("Enter a valid username and password."))?;
    value.set_sensitive(true);
    Ok(Some(value))
}

fn has_control(text: &str) -> bool {
    text.contains(char::is_control)
}

/// A `ServiceAccount` token or an EKS token. Both open a cluster, so neither belongs in a request to
/// a chart registry.
fn is_cluster_token(password: &str) -> bool {
    let mut parts = password.split('.');
    let (Some(_), Some(claims), Some(_), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return password.starts_with("k8s-aws-v1.");
    };
    URL_SAFE_NO_PAD.decode(claims).is_ok_and(|claims| {
        let claims = String::from_utf8_lossy(&claims);
        claims.contains("system:serviceaccount:") || claims.contains("kubernetes.io")
    })
}
