//! Reads of Secrets, and the ones that register repositories and destinations.
//!
//! These requests go through `Client::send`, because the typed calls of `kube` log an answer that
//! they cannot decode, and this one can hold a credential.
use super::invalid;
use crate::commands::helpers::write_outcome::plain_error;
use crate::models::{AppError, AppErrorKind};
use k8s_openapi::ByteString;
use k8s_openapi::api::core::v1::Secret;
use k8s_openapi::apimachinery::pkg::apis::meta::v1::{ListMeta, ObjectMeta};
use kube::api::{ApiResource, DynamicObject, GetParams, ListParams, Request};
use kube::client::Body;
use kube::core::Status;
use kube::{Client, Resource};
use serde::Deserialize;
use serde::de::DeserializeOwned;

pub(super) const SECRET_TYPE: &str = "argocd.argoproj.io/secret-type";
/// `kubectl apply` copies the whole Secret into it.
const LAST_APPLIED: &str = "kubectl.kubernetes.io/last-applied-configuration";
const PAGE_SIZE: u32 = 500;
const MAX_PAGES: usize = 20;

/// Every other field of `data` is skipped while the answer is decoded. No `Debug` on purpose.
#[derive(Deserialize)]
struct SecretHead {
    metadata: ObjectMeta,
    #[serde(default)]
    data: Option<PublicData>,
}

#[derive(Default, Deserialize)]
struct PublicData {
    name: Option<ByteString>,
    url: Option<ByteString>,
    server: Option<ByteString>,
}

#[derive(Deserialize)]
struct SecretHeads {
    #[serde(default)]
    metadata: ListMeta,
    items: Vec<SecretHead>,
}

/// One registered repository, credential template or destination.
pub(super) struct Registration {
    /// Metadata only.
    pub(super) live: DynamicObject,
    /// `repository`, `repo-creds` or `cluster`.
    pub(super) secret_type: String,
    pub(super) name: Option<String>,
    pub(super) url: Option<String>,
    pub(super) server: Option<String>,
}

impl From<SecretHead> for Registration {
    fn from(head: SecretHead) -> Self {
        let mut metadata = head.metadata;
        metadata.managed_fields = None;
        if let Some(annotations) = &mut metadata.annotations {
            annotations.remove(LAST_APPLIED);
        }
        let secret_type = metadata
            .labels
            .as_ref()
            .and_then(|labels| labels.get(SECRET_TYPE))
            .cloned()
            .unwrap_or_default();
        let mut live = DynamicObject::new(
            metadata.name.as_deref().unwrap_or_default(),
            &api_resource(),
        );
        live.metadata = metadata;
        let data = head.data.unwrap_or_default();
        Self {
            live,
            secret_type,
            name: text(data.name),
            url: text(data.url),
            server: text(data.server),
        }
    }
}

fn text(value: Option<ByteString>) -> Option<String> {
    value
        .and_then(|value| String::from_utf8(value.0).ok())
        .filter(|value| !value.is_empty())
}

pub(super) fn api_resource() -> ApiResource {
    ApiResource::erase::<Secret>(&())
}

pub(super) async fn get(
    client: &Client,
    namespace: &str,
    name: &str,
) -> Result<Registration, AppError> {
    let head: SecretHead = read(client, namespace, Read::Whole(name)).await?;
    Ok(head.into())
}

/// The metadata of one Secret. Kubernetes does not send its values.
pub(super) async fn metadata(
    client: &Client,
    namespace: &str,
    name: &str,
) -> Result<ObjectMeta, AppError> {
    let head: SecretHead = read(client, namespace, Read::Metadata(name)).await?;
    Ok(head.metadata)
}

/// One Secret with its values. Call it only inside the confirmed write.
pub(super) async fn with_values(
    client: &Client,
    namespace: &str,
    name: &str,
) -> Result<Secret, AppError> {
    read(client, namespace, Read::Whole(name)).await
}

/// Every registration of one type. It fails rather than leave one out, because a second Secret for
/// one address makes Argo CD pick either.
pub(super) async fn list(
    client: &Client,
    namespace: &str,
    secret_type: &str,
) -> Result<Vec<Registration>, AppError> {
    let mut found = Vec::new();
    let mut params = ListParams::default()
        .labels(&format!("{SECRET_TYPE}={secret_type}"))
        .limit(PAGE_SIZE);
    for _ in 0..MAX_PAGES {
        let page: SecretHeads = read(client, namespace, Read::List(&params)).await?;
        found.extend(page.items.into_iter().map(Registration::from));
        match page.metadata.continue_.filter(|token| !token.is_empty()) {
            Some(token) => params = params.continue_token(&token),
            None => return Ok(found),
        }
    }
    Err(invalid(
        "Argo CD has more registrations than KubeCove can check.",
    ))
}

enum Read<'a> {
    Whole(&'a str),
    Metadata(&'a str),
    List(&'a ListParams),
}

async fn read<T: DeserializeOwned>(
    client: &Client,
    namespace: &str,
    what: Read<'_>,
) -> Result<T, AppError> {
    let secrets = Request::new(Secret::url_path(&(), Some(namespace)));
    let request = match what {
        Read::Whole(name) => secrets.get(name, &GetParams::default()),
        Read::Metadata(name) => secrets.get_metadata(name, &GetParams::default()),
        Read::List(params) => secrets.list(params),
    }
    .map_err(|error| plain_error(kube::Error::BuildRequest(error)))?;
    let response = client
        .send(request.map(Body::from))
        .await
        .map_err(plain_error)?;
    let code = response.status();
    let answer = response
        .into_body()
        .collect_bytes()
        .await
        .map_err(plain_error)?;
    if !code.is_success() {
        let status = serde_json::from_slice::<Status>(&answer)
            .unwrap_or_else(|_| Status::failure("Kubernetes refused to read the Secret.", ""))
            // A gateway's own JSON has no code.
            .with_code(code.as_u16());
        return Err(plain_error(kube::Error::Api(status.boxed())));
    }
    // The parser's own error can quote the answer.
    serde_json::from_slice(&answer)
        .map_err(|_| AppError::new("The Secret could not be read.", AppErrorKind::Serialization))
}
