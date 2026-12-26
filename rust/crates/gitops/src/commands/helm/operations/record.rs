//! The release records in the cluster: one Secret or `ConfigMap` for each revision, in the form that
//! Helm itself reads and writes.
use super::{
    objects::text,
    write::{FIELD_MANAGER, Identity},
};
use crate::commands::{
    helm::storage::{MAX_STORED_RELEASE_BYTES, read_release, storage_revision},
    helpers::k8s_timestamp_to_datetime,
};
use crate::models::{
    AppError, AppErrorKind, HelmChartIdentity, HelmOperationTarget, HelmReleaseCondition,
    HelmStorageKind,
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use chrono::{DateTime, SecondsFormat, Utc};
use flate2::{Compression, write::GzEncoder};
use k8s_openapi::api::core::v1::{ConfigMap, Secret};
use kube::{
    Client,
    api::{Api, ApiResource, DeleteParams, DynamicObject, ListParams, PostParams, Preconditions},
};
use serde_json::{Map, Value, json};
use std::{collections::BTreeMap, io::Write as _};

/// Labels that Helm sets itself. The others belong to the user and are carried over.
const SYSTEM_LABELS: [&str; 6] = [
    "name",
    "owner",
    "status",
    "version",
    "createdAt",
    "modifiedAt",
];

pub(super) struct StoredRecord {
    pub(super) name: String,
    pub(super) identity: Identity,
    /// When Kubernetes stored it first.
    pub(super) created: Option<DateTime<Utc>>,
    pub(super) revision: i32,
    pub(super) status: HelmReleaseCondition,
    /// Without Helm's own.
    pub(super) labels: BTreeMap<String, String>,
    /// The decoded release, or why it cannot be read.
    pub(super) release: Result<Value, String>,
}

/// What a run does with the release record.
pub(super) struct RecordPlan {
    pub(super) name: String,
    pub(super) revision: i32,
    pub(super) labels: BTreeMap<String, String>,
    /// With the status that it has while the run goes on.
    pub(super) release: Value,
    /// The record an uninstall changes. Absent when the run creates the record.
    pub(super) identity: Option<Identity>,
    /// Every record of the release when it was reviewed, oldest first.
    pub(super) reviewed: Vec<StoredRecord>,
    pub(super) end: RecordEnd,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum RecordEnd {
    Deployed,
    /// An uninstall that keeps the history.
    Uninstalled,
    /// An uninstall that removes every record.
    Removed,
}

pub(super) fn record_name(release: &str, revision: i32) -> String {
    format!("sh.helm.release.v1.{release}.v{revision}")
}

pub(super) struct RecordStore<'a> {
    api: Api<DynamicObject>,
    resource: ApiResource,
    storage: HelmStorageKind,
    target: &'a HelmOperationTarget,
}

impl<'a> RecordStore<'a> {
    pub(super) fn new(
        client: &Client,
        storage: HelmStorageKind,
        target: &'a HelmOperationTarget,
    ) -> Self {
        let resource = match storage {
            HelmStorageKind::Secret => ApiResource::erase::<Secret>(&()),
            HelmStorageKind::ConfigMap => ApiResource::erase::<ConfigMap>(&()),
        };
        Self {
            api: Api::namespaced_with(client.clone(), &target.namespace, &resource),
            resource,
            storage,
            target,
        }
    }

    fn params(&self) -> ListParams {
        // The release name was validated, so it cannot add another selector.
        ListParams::default().labels(&format!("owner=helm,name={}", self.target.name))
    }

    /// Every record of the release, oldest first.
    pub(super) async fn list(&self) -> Result<Vec<StoredRecord>, AppError> {
        let listed = self.api.list(&self.params()).await.map_err(|error| {
            let error = AppError::from(error);
            AppError::new(
                format!(
                    "Could not read the records of release {}/{}: {}",
                    self.target.namespace, self.target.name, error.message
                ),
                error.kind,
            )
        })?;
        let mut records = listed
            .items
            .iter()
            .map(|object| self.stored(object))
            .collect::<Result<Vec<_>, _>>()?;
        records.sort_by_key(|record| record.revision);
        Ok(records)
    }

    /// Name, UID and `resourceVersion` of every record now, without its values.
    pub(super) async fn identities(&self) -> Result<Vec<(String, Identity)>, AppError> {
        let listed = self.api.list_metadata(&self.params()).await?;
        listed
            .items
            .into_iter()
            .map(|object| {
                let object = DynamicObject {
                    types: None,
                    metadata: object.metadata,
                    data: Value::Null,
                };
                let name = object.metadata.name.clone().unwrap_or_default();
                Ok((name, Identity::of(&object)?))
            })
            .collect()
    }

    fn stored(&self, object: &DynamicObject) -> Result<StoredRecord, AppError> {
        let name = object.metadata.name.clone().unwrap_or_default();
        let labels = object.metadata.labels.clone().unwrap_or_default();
        let data = object
            .data
            .get("data")
            .and_then(|data| data.get("release"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        let bytes = match self.storage {
            // The API adds its own base64 around the data of a Secret.
            HelmStorageKind::Secret => STANDARD
                .decode(data)
                .map_err(|_| "Its data is not base64.".to_owned()),
            HelmStorageKind::ConfigMap => Ok(data.as_bytes().to_vec()),
        };
        let release = bytes.and_then(|bytes| {
            if bytes.is_empty() {
                return Err("It holds no release.".into());
            }
            // The message names no content.
            read_release(&object.metadata, &bytes).map_err(|error| format!("{}.", error.message))
        });
        let body = release.as_ref().ok().and_then(|release| {
            let version = release.get("version")?.as_i64()?;
            i32::try_from(version).ok()
        });
        let revision = body
            .or_else(|| storage_revision(&object.metadata))
            .ok_or_else(|| {
                AppError::new(
                    format!("The release record {name} names no revision."),
                    AppErrorKind::InvalidResource,
                )
            })?;
        let status = release
            .as_ref()
            .ok()
            .map(|release| text(release, "/info/status"))
            .filter(|status| !status.is_empty())
            .or_else(|| labels.get("status").map(String::as_str))
            .map_or(HelmReleaseCondition::Unknown, parse_status);
        Ok(StoredRecord {
            identity: Identity::of(object)?,
            created: object
                .metadata
                .creation_timestamp
                .as_ref()
                .and_then(|time| k8s_timestamp_to_datetime(&time.0)),
            revision,
            status,
            labels: labels
                .into_iter()
                .filter(|(key, _)| !SYSTEM_LABELS.contains(&key.as_str()))
                .collect(),
            release,
            name,
        })
    }

    /// `AlreadyExists` means that another client recorded this revision first.
    pub(super) async fn create(&self, record: &DynamicObject) -> Result<Identity, kube::Error> {
        let stored = self.api.create(&post(), record).await?;
        Ok(identity_or_empty(&stored))
    }

    /// Replaces exactly the record version that `record` names.
    pub(super) async fn replace(&self, record: &DynamicObject) -> Result<Identity, kube::Error> {
        let name = record.metadata.name.clone().unwrap_or_default();
        let stored = self.api.replace(&name, &post(), record).await?;
        Ok(identity_or_empty(&stored))
    }

    pub(super) async fn remove(&self, name: &str, identity: &Identity) -> Result<(), kube::Error> {
        let params = DeleteParams {
            preconditions: Some(Preconditions {
                uid: Some(identity.uid.clone()),
                resource_version: Some(identity.resource_version.clone()),
            }),
            ..DeleteParams::default()
        };
        self.api.delete(name, &params).await.map(|_| ())
    }

    /// The object that holds `release`. With an identity it replaces that record.
    pub(super) fn object(
        &self,
        name: &str,
        labels: &BTreeMap<String, String>,
        release: &Value,
        identity: Option<&Identity>,
    ) -> Result<DynamicObject, AppError> {
        let encoded = encode(release)?;
        let mut labels = labels.clone();
        labels.extend([
            ("name".to_owned(), self.target.name.clone()),
            ("owner".to_owned(), "helm".to_owned()),
            (
                "status".to_owned(),
                text(release, "/info/status").to_owned(),
            ),
            (
                "version".to_owned(),
                release
                    .get("version")
                    .and_then(Value::as_i64)
                    .unwrap_or_default()
                    .to_string(),
            ),
            (
                if identity.is_some() {
                    "modifiedAt"
                } else {
                    "createdAt"
                }
                .to_owned(),
                Utc::now().timestamp().to_string(),
            ),
        ]);
        let mut object = DynamicObject::new(name, &self.resource).within(&self.target.namespace);
        object.metadata.labels = Some(labels);
        if let Some(identity) = identity {
            object.metadata.uid = Some(identity.uid.clone());
            object.metadata.resource_version = Some(identity.resource_version.clone());
        }
        object.data = match self.storage {
            HelmStorageKind::Secret => json!({
                "type": "helm.sh/release.v1",
                "data": { "release": STANDARD.encode(encoded) },
            }),
            HelmStorageKind::ConfigMap => json!({ "data": { "release": encoded } }),
        };
        Ok(object)
    }
}

fn post() -> PostParams {
    PostParams {
        dry_run: false,
        field_manager: Some(FIELD_MANAGER.into()),
    }
}

/// The write is stored, so a missing field must not turn into an error here. The next write of the
/// record is then refused by Kubernetes.
fn identity_or_empty(stored: &DynamicObject) -> Identity {
    Identity {
        uid: stored.metadata.uid.clone().unwrap_or_default(),
        resource_version: stored.metadata.resource_version.clone().unwrap_or_default(),
    }
}

fn encode(release: &Value) -> Result<String, AppError> {
    let failed = || {
        AppError::new(
            "Could not encode the release record.",
            AppErrorKind::Serialization,
        )
    };
    let json = serde_json::to_vec(release).map_err(|_| failed())?;
    let mut gzip = GzEncoder::new(Vec::new(), Compression::best());
    gzip.write_all(&json).map_err(|_| failed())?;
    let encoded = STANDARD.encode(gzip.finish().map_err(|_| failed())?);
    if encoded.len() > MAX_STORED_RELEASE_BYTES {
        return Err(AppError::new(
            format!(
                "The release record would need {} KiB, and Kubernetes stores at most 1024 KiB.",
                encoded.len().div_ceil(1024)
            ),
            AppErrorKind::Validation,
        ));
    }
    Ok(encoded)
}

pub(super) fn parse_status(status: &str) -> HelmReleaseCondition {
    match status {
        "deployed" => HelmReleaseCondition::Deployed,
        "failed" => HelmReleaseCondition::Failed,
        "pending-install" => HelmReleaseCondition::PendingInstall,
        "pending-upgrade" => HelmReleaseCondition::PendingUpgrade,
        "pending-rollback" => HelmReleaseCondition::PendingRollback,
        "uninstalling" => HelmReleaseCondition::Uninstalling,
        "uninstalled" => HelmReleaseCondition::Uninstalled,
        "superseded" => HelmReleaseCondition::Superseded,
        _ => HelmReleaseCondition::Unknown,
    }
}

pub(super) fn status_text(status: HelmReleaseCondition) -> &'static str {
    match status {
        HelmReleaseCondition::Deployed => "deployed",
        HelmReleaseCondition::Failed => "failed",
        HelmReleaseCondition::PendingInstall => "pending-install",
        HelmReleaseCondition::PendingUpgrade => "pending-upgrade",
        HelmReleaseCondition::PendingRollback => "pending-rollback",
        HelmReleaseCondition::Uninstalling => "uninstalling",
        HelmReleaseCondition::Uninstalled => "uninstalled",
        HelmReleaseCondition::Superseded => "superseded",
        HelmReleaseCondition::NotInstalled | HelmReleaseCondition::Unknown => "unknown",
    }
}

pub(super) fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Nanos, true)
}

pub(super) fn set_status(release: &mut Value, status: HelmReleaseCondition, description: &str) {
    if !release["info"].is_object() {
        release["info"] = json!({});
    }
    release["info"]["status"] = json!(status_text(status));
    release["info"]["description"] = json!(description);
}

pub(super) fn config(release: &Value) -> Map<String, Value> {
    release
        .get("config")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default()
}

pub(super) fn chart(release: &Value) -> Option<HelmChartIdentity> {
    let field = |name: &str| text(release, &format!("/chart/metadata/{name}")).to_owned();
    let name = field("name");
    (!name.is_empty()).then(|| HelmChartIdentity {
        name,
        version: field("version"),
        app_version: Some(field("appVersion")).filter(|version| !version.is_empty()),
    })
}

/// Unset means client-side apply, as in every record that Helm 3 wrote.
pub(super) fn uses_server_side_apply(release: &Value) -> bool {
    text(release, "/apply_method") == "ssa"
}
