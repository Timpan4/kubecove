//! The only way a Plan writes or deletes a Secret. The review of a write holds everything except
//! the credential, which is read inside the confirmed write and dropped with it.
//!
//! These requests go through `Client::send`, because the typed calls of `kube` log answers that
//! can hold the Secret, or a webhook message that repeats it.

use super::write::{FIELD_MANAGER, Identity, Write, patch_params};
use crate::models::{AppError, AppErrorKind};
use futures_util::future::BoxFuture;
use http::{HeaderValue, header::ACCEPT};
use k8s_openapi::ByteString;
use kube::{
    Client, Resource,
    api::{
        DeleteParams, DynamicObject, GetParams, ObjectMeta, PartialObjectMeta, Patch, PatchParams,
        PostParams,
    },
    client::Body,
    core::{Request, Status},
};
use serde::de::IgnoredAny;
use serde_json::{Value, json};
use std::{collections::BTreeMap, fmt};

const HIDDEN: &str = "(hidden)";
/// The answer to a live write then holds no values.
const METADATA_ONLY: &str =
    "application/json;as=PartialObjectMetadata;g=meta.k8s.io;v=v1,application/json";
/// Argo CD reads a Secret with this label as a repository, a credential template or a cluster.
const SECRET_TYPE_LABEL: &str = "argocd.argoproj.io/secret-type";
/// An admission webhook can put any text in the reason, so only these are repeated.
const REASONS: [&str; 13] = [
    "AlreadyExists",
    "BadRequest",
    "Conflict",
    "Forbidden",
    "InternalError",
    "Invalid",
    "MethodNotAllowed",
    "NotFound",
    "RequestEntityTooLarge",
    "ServiceUnavailable",
    "Timeout",
    "TooManyRequests",
    "Unauthorized",
];

/// The credential, as entries for `data` of the Secret.
pub struct SealedValues(BTreeMap<String, ByteString>);

impl SealedValues {
    pub fn new(data: BTreeMap<String, ByteString>) -> Self {
        Self(data)
    }
}

impl fmt::Debug for SealedValues {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("SealedValues(hidden)")
    }
}

/// Reads the credential. Runs once, inside the confirmed write and after every other check. `Err`
/// means that nothing is written, and its message is shown.
pub type SealedBuild =
    Box<dyn Fn(Client) -> BoxFuture<'static, Result<SealedValues, AppError>> + Send + Sync>;

pub(super) struct Sealed {
    /// Absent when the Secret is created.
    pub(super) identity: Option<Identity>,
    /// Everything that is sent, without the credential: a whole Secret or a merge patch.
    pub(super) shape: Value,
    pub(super) build: SealedBuild,
    /// The reviewed dry run of `shape`, with every value hidden.
    pub(super) after: Value,
}

impl Sealed {
    /// The reviewed shape with the credential in its `data`.
    pub(super) fn body(&self, values: SealedValues) -> Result<Value, AppError> {
        let mut body = self.shape.clone();
        for (key, value) in values.0 {
            for field in ["data", "stringData"] {
                if body
                    .get(field)
                    .and_then(|fields| fields.get(&key))
                    .is_some()
                {
                    return Err(AppError::new(
                        format!("The Secret key {key} is set twice. Nothing was written."),
                        AppErrorKind::Internal,
                    ));
                }
            }
            body.as_object_mut()
                .map(|root| root.entry("data").or_insert_with(|| json!({})))
                .and_then(Value::as_object_mut)
                .ok_or_else(|| {
                    AppError::new("The Secret has no valid data.", AppErrorKind::Internal)
                })?
                .insert(key, json!(value));
        }
        Ok(body)
    }

    /// Checks the shape on the server. The answer can hold what the Secret already stores.
    pub(super) async fn dry_run(
        &self,
        client: &Client,
        write: &Write,
    ) -> Result<DynamicObject, kube::Error> {
        let answer = self.send(client, write, &self.shape, true).await?;
        let mut object: DynamicObject =
            serde_json::from_slice(&answer).map_err(|_| unreadable())?;
        for field in ["data", "stringData"] {
            if let Some(Value::Object(values)) = object.data.get_mut(field) {
                for value in values.values_mut() {
                    *value = json!(HIDDEN);
                }
            }
        }
        Ok(object)
    }

    /// Sends the live write once and returns the UID.
    pub(super) async fn write(
        &self,
        client: &Client,
        write: &Write,
        body: &Value,
    ) -> Result<Option<String>, kube::Error> {
        let answer = self.send(client, write, body, false).await?;
        let object: Value = serde_json::from_slice(&answer).map_err(|_| unreadable())?;
        Ok(object
            .pointer("/metadata/uid")
            .and_then(Value::as_str)
            .map(str::to_owned))
    }

    async fn send(
        &self,
        client: &Client,
        write: &Write,
        body: &Value,
        dry_run: bool,
    ) -> Result<Vec<u8>, kube::Error> {
        let target = target(write);
        let request = if self.identity.is_some() {
            let params = patch_params(PatchParams::default(), dry_run);
            target.patch(&write.name, &params, &Patch::Merge(body))
        } else {
            let params = PostParams {
                dry_run,
                field_manager: Some(FIELD_MANAGER.into()),
            };
            target.create(&params, body.to_string().into_bytes())
        };
        let mut request = request.map_err(kube::Error::BuildRequest)?;
        if !dry_run {
            want_metadata(&mut request);
        }
        exchange(client, request).await
    }
}

/// The value that makes this Secret an Argo CD repository, credential template or cluster. Only
/// such a Secret can be deleted.
pub(super) fn registration(metadata: &ObjectMeta) -> Option<&str> {
    let value = metadata.labels.as_ref()?.get(SECRET_TYPE_LABEL)?;
    matches!(value.as_str(), "repository" | "repo-creds" | "cluster").then_some(value.as_str())
}

/// Deletes a Secret, or checks that on the server. The answer can be the whole Secret, for
/// example when a finalizer delays the deletion, so nothing of it is returned.
pub(super) async fn delete(
    client: &Client,
    write: &Write,
    params: &DeleteParams,
) -> Result<(), kube::Error> {
    let mut request = target(write)
        .delete(&write.name, params)
        .map_err(kube::Error::BuildRequest)?;
    want_metadata(&mut request);
    let answer = exchange(client, request).await?;
    serde_json::from_slice::<IgnoredAny>(&answer).map_err(|_| unreadable())?;
    Ok(())
}

/// Annotations can hold a copy of the values, so a metadata read is not harmless either.
pub(super) async fn metadata(
    client: &Client,
    write: &Write,
) -> Result<Option<ObjectMeta>, kube::Error> {
    let request = target(write)
        .get_metadata(&write.name, &GetParams::default())
        .map_err(kube::Error::BuildRequest)?;
    match exchange(client, request).await {
        Ok(answer) => serde_json::from_slice::<PartialObjectMeta<DynamicObject>>(&answer)
            .map(|object| Some(object.metadata))
            .map_err(|_| unreadable()),
        Err(kube::Error::Api(status)) if status.code == 404 => Ok(None),
        Err(error) => Err(error),
    }
}

fn target(write: &Write) -> Request {
    Request::new(DynamicObject::url_path(
        &write.resource,
        write.namespace.as_deref(),
    ))
}

fn want_metadata(request: &mut http::Request<Vec<u8>>) {
    request
        .headers_mut()
        .insert(ACCEPT, HeaderValue::from_static(METADATA_ONLY));
}

/// Sends one request. An error never holds text from the answer.
async fn exchange(
    client: &Client,
    request: http::Request<Vec<u8>>,
) -> Result<Vec<u8>, kube::Error> {
    let response = client.send(request.map(Body::from)).await?;
    let code = response.status();
    let answer = response.into_body().collect_bytes().await;
    if code.is_success() {
        return answer.map(|bytes| bytes.to_vec());
    }
    let reason = answer
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Status>(&bytes).ok())
        .and_then(|status| REASONS.into_iter().find(|known| *known == status.reason));
    Err(refused(code.as_u16(), reason))
}

/// A Kubernetes error without its message, which can repeat the request.
fn refused(code: u16, reason: Option<&str>) -> kube::Error {
    let message = match reason {
        Some(reason) => format!("Kubernetes refused the Secret: {reason} ({code})."),
        None => format!("Kubernetes refused the Secret with status {code}."),
    };
    let status = Status::failure(&message, reason.unwrap_or_default()).with_code(code);
    kube::Error::Api(status.boxed())
}

/// The parser's own error can quote the answer.
fn unreadable() -> kube::Error {
    kube::Error::Service(Box::new(std::io::Error::new(
        std::io::ErrorKind::InvalidData,
        "The answer from Kubernetes could not be read.",
    )))
}
