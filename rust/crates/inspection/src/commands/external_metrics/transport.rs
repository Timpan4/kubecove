//! One bounded GET to a provider, through the Kubernetes Service proxy or directly.
//!
//! No failure carries the provider's own text or the URL, because either can quote a credential.

use super::profiles::{StoredProvider, is_loopback, parse_url};
use super::store::{ExternalProviderStore, OpenedProvider};
use crate::commands::ClusterAccess;
use crate::models::{
    AppError, AppErrorKind, ExternalProviderAuth, ExternalProviderEndpoint, ExternalProviderKind,
    ExternalProviderState, MetricCoverage, kube_error_kind,
};
use http::{Request, StatusCode, header};
use http_body_util::{BodyExt, LengthLimitError, Limited};
use kube::client::Body;
use reqwest::Url;
use serde::de::DeserializeOwned;
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(15);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(8);
pub(super) const MAX_RESPONSE_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Failure {
    /// The workspace was left. The whole command ends.
    Cancelled,
    Denied(u16),
    TimedOut,
    Unreachable,
    TooLarge,
    Redirected,
    NotFound,
    Status(u16),
    Incompatible,
    /// The provider holds several clusters, and the profile does not say which one is meant.
    SeveralClusters,
}

impl Failure {
    pub fn state(self) -> ExternalProviderState {
        match self {
            Self::Denied(_) => ExternalProviderState::Denied,
            Self::Cancelled | Self::TimedOut | Self::Unreachable | Self::Status(_) => {
                ExternalProviderState::Unreachable
            }
            Self::TooLarge
            | Self::Redirected
            | Self::NotFound
            | Self::Incompatible
            | Self::SeveralClusters => ExternalProviderState::Incompatible,
        }
    }

    pub fn coverage(self) -> MetricCoverage {
        match self {
            Self::Denied(_) => MetricCoverage::Denied,
            Self::TimedOut => MetricCoverage::TimedOut,
            _ => MetricCoverage::Failed,
        }
    }

    pub fn message(self, kind: ExternalProviderKind) -> String {
        match self {
            Self::Cancelled => "The request was cancelled.".into(),
            Self::Denied(status) => format!("The provider refused the request ({status})."),
            Self::TimedOut => format!(
                "The provider did not answer within {} seconds.",
                TIMEOUT.as_secs()
            ),
            Self::Unreachable => "The provider could not be reached.".into(),
            Self::TooLarge => {
                "The answer was too large. Choose a shorter time range or fewer objects.".into()
            }
            Self::Redirected => {
                "The provider redirected the request. KubeCove does not follow redirects.".into()
            }
            Self::NotFound => {
                "Nothing answers at this address (404). Check the Service, port and path prefix."
                    .into()
            }
            Self::Status(status) => format!("The provider could not answer ({status})."),
            Self::Incompatible => match kind {
                ExternalProviderKind::Prometheus => {
                    "The answer is not from the Prometheus HTTP API.".into()
                }
                ExternalProviderKind::OpenCost => {
                    "The answer is not from the OpenCost allocation API.".into()
                }
            },
            Self::SeveralClusters => {
                "The provider holds several clusters. Add a cluster label to it.".into()
            }
        }
    }
}

enum Route {
    Proxy { client: kube::Client, base: String },
    Direct { client: reqwest::Client, base: Url },
}

pub(super) struct Provider {
    profile: StoredProvider,
    secret: Option<String>,
    route: Route,
}

impl Provider {
    pub async fn open(
        providers: &ExternalProviderStore,
        id: &str,
        access: &ClusterAccess,
        cluster_context: &str,
    ) -> Result<Self, AppError> {
        let OpenedProvider { provider, secret } =
            providers.open(id, cluster_context, access.source_key())?;
        let route = match &provider.endpoint {
            ExternalProviderEndpoint::ServiceProxy {
                namespace,
                service,
                port,
                scheme,
                path_prefix,
            } => Route::Proxy {
                // Fails closed: another kubeconfig's cluster must not answer for this one.
                client: access.preview_client(cluster_context).await?,
                base: format!(
                    "/api/v1/namespaces/{namespace}/services/{scheme}:{service}:{port}/proxy{}",
                    path_prefix.trim_end_matches('/')
                ),
            },
            ExternalProviderEndpoint::Url { base_url } => {
                let base = parse_url(base_url)?;
                let mut client = reqwest::Client::builder()
                    // A redirect could carry the credential to another origin.
                    .redirect(reqwest::redirect::Policy::none())
                    .connect_timeout(CONNECT_TIMEOUT)
                    .timeout(TIMEOUT);
                // A proxy would read the credential of a plain request, and its loopback is not
                // this machine. reqwest exempts neither.
                if is_loopback(&base) || (base.scheme() == "http" && secret.is_some()) {
                    client = client.no_proxy();
                }
                Route::Direct {
                    client: client.build().map_err(|error| {
                        AppError::new(
                            "The metrics connection could not be prepared.",
                            AppErrorKind::Network,
                        )
                        .with_source(error.without_url())
                    })?,
                    base,
                }
            }
        };
        Ok(Self {
            profile: provider,
            secret,
            route,
        })
    }

    pub fn kind(&self) -> ExternalProviderKind {
        self.profile.kind
    }

    pub fn profile(&self) -> &StoredProvider {
        &self.profile
    }

    /// Fails when the profile is of the other kind.
    pub fn require(&self, kind: ExternalProviderKind) -> Result<(), AppError> {
        if self.profile.kind == kind {
            return Ok(());
        }
        Err(super::profiles::invalid(match kind {
            ExternalProviderKind::Prometheus => "This provider has no metric history.",
            ExternalProviderKind::OpenCost => "This provider has no cost allocation.",
        }))
    }

    /// Reads `path` as JSON. The time limit covers the whole answer, the size limit its
    /// decompressed bytes.
    pub async fn get<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, String)],
    ) -> Result<T, Failure> {
        let bytes = tokio::time::timeout(TIMEOUT, async {
            match &self.route {
                Route::Proxy { client, base } => proxied(client, base, path, query).await,
                Route::Direct { client, base } => self.direct(client, base, path, query).await,
            }
        })
        .await
        .map_err(|_| Failure::TimedOut)??;
        serde_json::from_slice(&bytes).map_err(|_| Failure::Incompatible)
    }

    async fn direct(
        &self,
        client: &reqwest::Client,
        base: &Url,
        path: &str,
        query: &[(&str, String)],
    ) -> Result<Vec<u8>, Failure> {
        let mut url = base.clone();
        url.set_path(&format!("{}{path}", base.path().trim_end_matches('/')));
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        let mut request = client.get(url);
        if let Some(secret) = &self.secret {
            request = match self.profile.auth {
                ExternalProviderAuth::BearerToken => request.bearer_auth(secret),
                ExternalProviderAuth::Basic => request.basic_auth(
                    self.profile.username.as_deref().unwrap_or_default(),
                    Some(secret),
                ),
                ExternalProviderAuth::None => request,
            };
        }
        let failed = |error: reqwest::Error| {
            if error.is_timeout() {
                Failure::TimedOut
            } else {
                Failure::Unreachable
            }
        };
        let mut response = request.send().await.map_err(failed)?;
        accept(response.status())?;
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(failed)? {
            if chunk.len() > MAX_RESPONSE_BYTES - bytes.len() {
                return Err(Failure::TooLarge);
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(bytes)
    }
}

async fn proxied(
    client: &kube::Client,
    base: &str,
    path: &str,
    query: &[(&str, String)],
) -> Result<Vec<u8>, Failure> {
    let mut url = Url::parse("http://proxy.invalid/").map_err(|_| Failure::Unreachable)?;
    url.set_path(&format!("{base}{path}"));
    if !query.is_empty() {
        url.query_pairs_mut().extend_pairs(query);
    }
    let target = match url.query() {
        Some(query) => format!("{}?{query}", url.path()),
        None => url.path().to_owned(),
    };
    let request = Request::get(target)
        .header(header::ACCEPT, "application/json")
        .body(Body::empty())
        .map_err(|_| Failure::Unreachable)?;
    let response = client
        .send(request)
        .await
        .map_err(|error| kube_failure(&error))?;
    accept(response.status())?;
    match Limited::new(response.into_body(), MAX_RESPONSE_BYTES)
        .collect()
        .await
    {
        Ok(body) => Ok(body.to_bytes().to_vec()),
        Err(error) if error.is::<LengthLimitError>() => Err(Failure::TooLarge),
        Err(error) => Err(error
            .downcast_ref::<kube::Error>()
            .map_or(Failure::Unreachable, kube_failure)),
    }
}

fn kube_failure(error: &kube::Error) -> Failure {
    match kube_error_kind(error) {
        AppErrorKind::Cancelled => Failure::Cancelled,
        AppErrorKind::CredentialUnavailable => Failure::Denied(401),
        AppErrorKind::Forbidden => Failure::Denied(403),
        _ => Failure::Unreachable,
    }
}

fn accept(status: StatusCode) -> Result<(), Failure> {
    match status {
        status if status.is_success() => Ok(()),
        status if status.is_redirection() => Err(Failure::Redirected),
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(Failure::Denied(status.as_u16())),
        StatusCode::NOT_FOUND => Err(Failure::NotFound),
        StatusCode::GATEWAY_TIMEOUT | StatusCode::REQUEST_TIMEOUT => Err(Failure::TimedOut),
        status => Err(Failure::Status(status.as_u16())),
    }
}
