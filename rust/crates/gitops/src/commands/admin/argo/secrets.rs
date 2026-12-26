//! The registrations Argo CD keeps in Secrets, without their credentials.
//!
//! The API server answers with whole Secrets. Only the fields named here are deserialized: `name`,
//! `url`, `type` and `server`, and no annotation, because `kubectl apply` stores a full copy of the
//! Secret in one. Everything else is skipped, and the answer itself is dropped here.
use crate::commands::admin::lists::outcome;
use crate::commands::delivery::argo::source::repository;
use crate::models::{AppError, AppErrorKind, DeliveryObjectRef, GitOpsReadGap, GitOpsReadOutcome};
use k8s_openapi::ByteString;
use k8s_openapi::apimachinery::pkg::apis::meta::v1::OwnerReference;
use kube::Client;
use kube::api::ListParams;
use kube::core::Request;
use serde::Deserialize;
use std::collections::BTreeMap;

const SECRET_TYPE: &str = "argocd.argoproj.io/secret-type";
/// Registrations read for one instance.
const LIMIT: u32 = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Role {
    Repository,
    CredentialTemplate,
    Cluster,
}

/// One registration. Addresses are without credentials.
pub(super) struct Registration {
    pub(super) object: DeliveryObjectRef,
    pub(super) role: Role,
    pub(super) managed_by: Option<DeliveryObjectRef>,
    pub(super) name: Option<String>,
    pub(super) url: Option<String>,
    pub(super) repository_type: Option<String>,
    pub(super) server: Option<String>,
}

// None of these derive `Debug`, so no error or log can print them.
#[derive(Deserialize)]
struct Answer {
    #[serde(default)]
    metadata: Page,
    #[serde(default)]
    items: Vec<Secret>,
}

#[derive(Default, Deserialize)]
struct Page {
    #[serde(rename = "continue")]
    next: Option<String>,
}

#[derive(Deserialize)]
struct Secret {
    metadata: Identity,
    data: Option<Fields>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Identity {
    name: String,
    uid: Option<String>,
    labels: Option<BTreeMap<String, String>>,
    owner_references: Option<Vec<OwnerReference>>,
}

#[derive(Default, Deserialize)]
struct Fields {
    name: Option<ByteString>,
    url: Option<ByteString>,
    r#type: Option<ByteString>,
    server: Option<ByteString>,
}

/// The caller has checked that the user may administer this instance.
pub(super) async fn read(
    client: &Client,
    cluster: &str,
    namespace: &str,
) -> Result<(Vec<Registration>, Option<GitOpsReadGap>), AppError> {
    let params = ListParams::default()
        .labels(&format!("{SECRET_TYPE} in (repository,repo-creds,cluster)"))
        .limit(LIMIT);
    let gap = |permission: String, outcome| GitOpsReadGap {
        permission,
        namespace: Some(namespace.to_owned()),
        outcome,
    };
    let list = match answer(client, namespace, &params).await {
        Ok(list) => list,
        Err(error) => {
            let gap = gap("list secrets".into(), outcome(error)?);
            return Ok((Vec::new(), Some(gap)));
        }
    };
    let cut = list
        .metadata
        .next
        .is_some_and(|token| !token.is_empty())
        .then(|| {
            gap(
                format!("list secrets after the first {LIMIT}"),
                GitOpsReadOutcome::Failed,
            )
        });
    let registrations = list
        .items
        .into_iter()
        .filter_map(|secret| registration(cluster, namespace, secret))
        .collect();
    Ok((registrations, cut))
}

/// Parsed here and not by `kube`, which logs the whole answer when it cannot parse it.
async fn answer(client: &Client, namespace: &str, params: &ListParams) -> Result<Answer, AppError> {
    let request = Request::new(format!("/api/v1/namespaces/{namespace}/secrets"))
        .list(params)
        .map_err(|_| unreadable())?;
    let text = client.request_text(request).await?;
    serde_json::from_str(&text).map_err(|_| unreadable())
}

fn unreadable() -> AppError {
    AppError::new("Secrets could not be read", AppErrorKind::Serialization)
}

fn registration(cluster: &str, namespace: &str, secret: Secret) -> Option<Registration> {
    let metadata = secret.metadata;
    let data = secret.data.unwrap_or_default();
    let role = match metadata.labels.as_ref()?.get(SECRET_TYPE)?.as_str() {
        "repository" => Role::Repository,
        "repo-creds" => Role::CredentialTemplate,
        "cluster" => Role::Cluster,
        _ => return None,
    };
    let text = |value: Option<ByteString>| {
        value
            .and_then(|bytes| String::from_utf8(bytes.0).ok())
            .map(|text| text.trim().to_owned())
            .filter(|text| !text.is_empty())
    };
    let address = |value| text(value).map(|url| repository(&url));
    let managed_by = metadata
        .owner_references
        .into_iter()
        .flatten()
        .find(|owner| owner.controller == Some(true))
        .map(|owner| DeliveryObjectRef {
            cluster: cluster.to_owned(),
            api_version: Some(owner.api_version),
            kind: owner.kind,
            namespace: Some(namespace.to_owned()),
            name: owner.name,
            uid: Some(owner.uid),
        });
    Some(Registration {
        object: DeliveryObjectRef {
            cluster: cluster.to_owned(),
            api_version: Some("v1".into()),
            kind: "Secret".into(),
            namespace: Some(namespace.to_owned()),
            name: metadata.name,
            uid: metadata.uid,
        },
        role,
        managed_by,
        name: text(data.name),
        url: address(data.url),
        repository_type: text(data.r#type),
        server: address(data.server),
    })
}
