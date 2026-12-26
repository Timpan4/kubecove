use super::connected::ConnectedArgo;
use crate::commands::delivery::redact::without_credentials;
use crate::models::AppErrorKind;
use crate::models::{
    AppError, ArgoApplicationRef, ArgoManagedResource, ArgoServerEndpoint,
    normalize_service_tunnel_endpoint,
};
use reqwest::{Certificate, Client as HttpClient, StatusCode};
use serde_json::Value;
use std::{net::SocketAddr, time::Duration};

const MAX_RESPONSE_BYTES: usize = 2 * 1024 * 1024;
const RESPONSE_TOO_LARGE: &str = "Argo CD response exceeded size limit";

fn response_too_large() -> AppError {
    AppError::new(RESPONSE_TOO_LARGE, AppErrorKind::ArgoApi)
}

/// Whether a read failed only because the response exceeded `MAX_RESPONSE_BYTES`.
pub(crate) fn is_response_too_large(error: &AppError) -> bool {
    error.kind == AppErrorKind::ArgoApi && error.message == RESPONSE_TOO_LARGE
}

pub(crate) async fn api_get(connection: &ConnectedArgo, path: &str) -> Result<Value, AppError> {
    let request = connection.client.get(url(&connection.profile.url, path)?);
    send_api(connection, request).await
}

/// Argo CD stores the refresh request before it waits for the controller, so this GET writes.
pub(crate) async fn api_refresh(connection: &ConnectedArgo, path: &str) -> Result<Value, AppError> {
    let request = connection.client.get(url(&connection.profile.url, path)?);
    send_write(connection, request, refused_write).await
}

pub(crate) async fn api_post(
    connection: &ConnectedArgo,
    path: &str,
    payload: Value,
) -> Result<Value, AppError> {
    let request = connection
        .client
        .post(url(&connection.profile.url, path)?)
        .json(&payload);
    send_write(connection, request, refused_write).await
}

/// A POST that Argo CD answers without storing anything, such as rendering a draft.
pub(crate) async fn api_post_read(
    connection: &ConnectedArgo,
    path: &str,
    payload: Value,
) -> Result<Value, AppError> {
    let request = connection
        .client
        .post(url(&connection.profile.url, path)?)
        .json(&payload);
    send_api(connection, request).await
}

/// Runs a resource action, whose objects Argo CD changes one by one.
pub(crate) async fn api_post_action(
    connection: &ConnectedArgo,
    path: &str,
    payload: Value,
) -> Result<Value, AppError> {
    let request = connection
        .client
        .post(url(&connection.profile.url, path)?)
        .json(&payload);
    send_write(connection, request, refused_action).await
}

/// Argo CD refuses every request but a GET with a 415 unless it declares JSON, also without a body.
pub(crate) async fn api_delete(connection: &ConnectedArgo, path: &str) -> Result<Value, AppError> {
    let request = connection
        .client
        .delete(url(&connection.profile.url, path)?)
        .header(reqwest::header::CONTENT_TYPE, "application/json");
    send_write(connection, request, refused_write).await
}

/// A sync, rollback or termination is one stored change, so a client error means nothing was
/// stored. A server error can follow the change.
fn refused_write(status: StatusCode, _message: Option<&str>) -> bool {
    status != StatusCode::REQUEST_TIMEOUT && !status.is_server_error()
}

/// An action that fails after its first change still answers with a client error from Kubernetes,
/// so only the messages of Argo CD's own session and permission checks prove that nothing ran.
fn refused_action(status: StatusCode, message: Option<&str>) -> bool {
    match status {
        StatusCode::UNAUTHORIZED => message.is_some_and(|message| {
            message == "no session information" || message.starts_with("invalid session: ")
        }),
        StatusCode::FORBIDDEN => message == Some("permission denied"),
        _ => false,
    }
}

/// Sends a request that changes Argo CD. `refused` tells which failures prove that nothing changed.
/// [`AppErrorKind::Transport`] marks every other one, so its outcome is unconfirmed and nobody may
/// repeat it blindly.
async fn send_write(
    connection: &ConnectedArgo,
    request: reqwest::RequestBuilder,
    refused: fn(StatusCode, Option<&str>) -> bool,
) -> Result<Value, AppError> {
    let response = match request.bearer_auth(&connection.token).send().await {
        Ok(response) => response,
        // Without a connection no request was sent.
        Err(error) if error.is_connect() || error.is_builder() => {
            return Err(safe_http_error(error));
        }
        Err(error) => return Err(unconfirmed_write(&safe_http_error(error))),
    };
    let status = response.status();
    if status.is_success() {
        // The status alone is the acceptance. A large Application can exceed the body limit.
        return Ok(response_json(response).await.unwrap_or(Value::Null));
    }
    let message = status_message(response).await;
    let error = status_error(status, message.as_deref());
    Err(if refused(status, message.as_deref()) {
        error
    } else {
        unconfirmed_write(&error)
    })
}

pub(super) fn unconfirmed_write(error: &AppError) -> AppError {
    AppError::new(
        format!(
            "The operation was sent, but its result is unconfirmed. {}",
            error.message
        ),
        AppErrorKind::Transport,
    )
}

async fn send_api(
    connection: &ConnectedArgo,
    request: reqwest::RequestBuilder,
) -> Result<Value, AppError> {
    let response = request
        .bearer_auth(&connection.token)
        .send()
        .await
        .map_err(safe_http_error)?;
    let status = response.status();
    if !status.is_success() {
        let message = status_message(response).await;
        return Err(status_error(status, message.as_deref()));
    }
    response_json(response).await
}

pub(super) async fn response_json(response: reqwest::Response) -> Result<Value, AppError> {
    let bytes = capped_response_bytes(response).await?;
    serde_json::from_slice(&bytes).map_err(|error| {
        AppError::new("invalid Argo CD response", AppErrorKind::ArgoApi).with_source(error)
    })
}

async fn status_message(response: reqwest::Response) -> Option<String> {
    let body = capped_response_bytes(response).await.unwrap_or_default();
    let body = &body[..body.len().min(4096)];
    let value = serde_json::from_slice::<Value>(body).ok()?;
    value
        .get("message")
        .or_else(|| value.get("error"))
        .and_then(Value::as_str)
        // A Git error can quote a repository URL with its token.
        .map(|message| safe_message(&without_credentials(message)))
}

fn status_error(status: StatusCode, message: Option<&str>) -> AppError {
    AppError::new(
        message.map_or_else(
            || format!("Argo CD API request failed ({status})"),
            |message| format!("Argo CD API request failed ({status}): {message}"),
        ),
        AppErrorKind::ArgoApi,
    )
}

async fn capped_response_bytes(mut response: reqwest::Response) -> Result<Vec<u8>, AppError> {
    if response
        .content_length()
        .is_some_and(|length| length > MAX_RESPONSE_BYTES as u64)
    {
        return Err(response_too_large());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(safe_http_error)? {
        push_capped_chunk(&mut bytes, &chunk)?;
    }
    Ok(bytes)
}

fn push_capped_chunk(bytes: &mut Vec<u8>, chunk: &[u8]) -> Result<(), AppError> {
    if chunk.len() > MAX_RESPONSE_BYTES.saturating_sub(bytes.len()) {
        return Err(response_too_large());
    }
    bytes.extend_from_slice(chunk);
    Ok(())
}

pub(super) fn safe_message(value: &str) -> String {
    value
        .chars()
        .filter(|character| !character.is_control())
        .take(240)
        .collect()
}

pub(crate) fn redact_secret_fields(value: &mut Value) {
    match value {
        Value::Object(map) => {
            let is_secret = map.get("kind").and_then(Value::as_str) == Some("Secret");
            if is_secret {
                for key in ["data", "stringData"] {
                    if let Some(Value::Object(data)) = map.get_mut(key) {
                        for item in data.values_mut() {
                            *item = Value::String("[REDACTED]".into());
                        }
                    }
                }
                // kubectl stores the complete previous document, including Secret data.
                if let Some(annotation) = map
                    .get_mut("metadata")
                    .and_then(|metadata| metadata.get_mut("annotations"))
                    .and_then(|annotations| {
                        annotations.get_mut("kubectl.kubernetes.io/last-applied-configuration")
                    })
                {
                    *annotation = Value::String("[REDACTED]".into());
                }
            }
            for child in map.values_mut() {
                redact_secret_fields(child);
            }
        }
        Value::Array(values) => {
            for child in values {
                redact_secret_fields(child);
            }
        }
        _ => {}
    }
}

pub(super) fn safe_http_error(error: reqwest::Error) -> AppError {
    AppError::new(
        format!("Argo CD request failed: {}", error.without_url()),
        AppErrorKind::ArgoConnection,
    )
}

/// How an Argo CD client verifies the server certificate.
pub(super) enum ServerTrust {
    /// Platform roots plus an optional session CA, or no verification for this session only.
    Default {
        insecure_tls: bool,
        custom_ca_pem: Option<Vec<u8>>,
    },
    /// Exactly the certificate confirmed for a private Service tunnel.
    Pinned(rustls::ClientConfig),
}

pub(super) fn http_client(
    trust: ServerTrust,
    resolved_host: Option<(&str, SocketAddr)>,
) -> Result<HttpClient, AppError> {
    let mut builder = HttpClient::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(15))
        .connect_timeout(Duration::from_secs(8));
    if let Some((host, address)) = resolved_host {
        // The URL still contains `host`, so reqwest keeps its Host header and HTTPS SNI.
        builder = builder.resolve(host, address).no_proxy();
    }
    match trust {
        ServerTrust::Default {
            insecure_tls,
            custom_ca_pem,
        } => {
            if insecure_tls {
                builder = builder.danger_accept_invalid_certs(true);
            }
            if let Some(pem) = custom_ca_pem {
                let certificate = Certificate::from_pem(&pem).map_err(|error| {
                    AppError::new("invalid custom CA", AppErrorKind::ArgoConnection)
                        .with_source(error)
                })?;
                builder = builder.add_root_certificate(certificate);
            }
        }
        ServerTrust::Pinned(config) => builder = builder.tls_backend_preconfigured(config),
    }
    builder.build().map_err(safe_http_error)
}

pub(crate) fn normalize_endpoint(
    endpoint: ArgoServerEndpoint,
) -> Result<(ArgoServerEndpoint, String), AppError> {
    match endpoint {
        ArgoServerEndpoint::ExternalHttps { url } => {
            let url = canonical_url(&url)?
                .to_string()
                .trim_end_matches('/')
                .to_string();
            Ok((ArgoServerEndpoint::ExternalHttps { url: url.clone() }, url))
        }
        ArgoServerEndpoint::ServiceTunnel {
            namespace,
            service_name,
            service_port,
            scheme,
            root_path,
            tls_server_name,
        } => normalize_service_tunnel_endpoint(
            namespace,
            service_name,
            service_port,
            scheme,
            root_path,
            tls_server_name,
        ),
    }
}

/// `/api/v1/applications/{name}/{segments}?{query}`, relative to the Argo CD base URL.
/// Every segment and query value is percent-encoded, absent query values are skipped, and
/// the `?` is always present.
pub(super) fn application_api_path(
    name: &str,
    segments: &[&str],
    query: &[(&str, Option<&str>)],
) -> String {
    let mut path = reqwest::Url::parse("https://argo.invalid/")
        .expect("constant Argo CD API base URL is valid");
    path.path_segments_mut()
        .expect("constant Argo CD API base URL has a path")
        .extend(["api", "v1", "applications"])
        .push(name)
        .extend(segments);
    {
        let mut pairs = path.query_pairs_mut();
        for (key, value) in query {
            if let Some(value) = value {
                pairs.append_pair(key, value);
            }
        }
    }
    format!("{}?{}", path.path(), path.query().unwrap_or_default())
}

/// The resource-actions listing for one managed resource of an application.
pub(super) fn resource_actions_path(
    application: &ArgoApplicationRef,
    resource: &ArgoManagedResource,
) -> String {
    application_api_path(
        &application.name,
        &["resource", "actions"],
        &[
            ("appNamespace", application.namespace.as_deref()),
            ("project", application.project.as_deref()),
            ("group", resource.group.as_deref()),
            ("version", resource.version.as_deref()),
            ("kind", resource.kind.as_deref()),
            ("namespace", resource.namespace.as_deref()),
            ("resourceName", resource.name.as_deref()),
        ],
    )
}

pub(super) fn url(base: &str, path: &str) -> Result<String, AppError> {
    let mut base = argo_url(base)?;
    if !base.path().ends_with('/') {
        base.set_path(&format!("{}/", base.path()));
    }
    base.join(path.trim_start_matches('/'))
        .map(|value| value.to_string())
        .map_err(|error| {
            AppError::new("invalid Argo CD API path", AppErrorKind::ArgoConnection)
                .with_source(error)
        })
}

pub(super) fn argo_url(value: &str) -> Result<reqwest::Url, AppError> {
    let mut base = reqwest::Url::parse(value.trim()).map_err(|error| {
        AppError::new("invalid Argo CD URL", AppErrorKind::ArgoConnection).with_source(error)
    })?;
    if !matches!(base.scheme(), "http" | "https") {
        return Err(AppError::new(
            "invalid Argo CD URL",
            AppErrorKind::ArgoConnection,
        ));
    }
    if !base.username().is_empty() || base.password().is_some() {
        return Err(AppError::new(
            "Argo CD URL must not contain credentials",
            AppErrorKind::ArgoConnection,
        ));
    }
    base.set_query(None);
    base.set_fragment(None);
    Ok(base)
}

pub(super) fn canonical_url(value: &str) -> Result<reqwest::Url, AppError> {
    let mut base = reqwest::Url::parse(value.trim()).map_err(|error| {
        AppError::new("invalid Argo CD URL", AppErrorKind::ArgoConnection).with_source(error)
    })?;
    if base.scheme() != "https" {
        return Err(AppError::new(
            "Argo CD URL must use HTTPS",
            AppErrorKind::ArgoConnection,
        ));
    }
    if !base.username().is_empty() || base.password().is_some() {
        return Err(AppError::new(
            "Argo CD URL must not contain credentials",
            AppErrorKind::ArgoConnection,
        ));
    }
    base.set_query(None);
    base.set_fragment(None);
    Ok(base)
}

#[cfg(test)]
mod tests;
