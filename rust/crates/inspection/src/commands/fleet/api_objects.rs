//! Traces that clients left on stored objects of the API versions they used.

use super::reads::{Format, Kind, Listing, Query, Reader, owner};
use crate::models::{AppError, FleetApiEvidence, FleetApiEvidenceBasis, FleetArea};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use kube::api::ListParams;
use kubecove_kube::commands::list_projection::bounded_join_all;
use serde::Deserialize;
use std::collections::BTreeMap;

const MAX_OBJECTS: usize = 5_000;
const MAX_KIND_READS: usize = 4;
/// Traces listed for one API version. The report counts all objects that have one.
const MAX_EVIDENCE: usize = 50;
const LAST_APPLIED: &str = "kubectl.kubernetes.io/last-applied-configuration";

pub(super) type Objects = Listing<ObjectRow>;

/// An object reduced to who owns it and which API versions its writers used.
#[derive(Clone, Deserialize)]
#[serde(from = "RawObject")]
pub(super) struct ObjectRow {
    metadata: ObjectMeta,
    managed: Vec<ManagedFields>,
    /// The API version in the last applied manifest. The manifest itself is dropped.
    applied: Option<String>,
}

#[derive(Deserialize)]
struct RawObject {
    #[serde(default)]
    metadata: RawMetadata,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct RawMetadata {
    name: Option<String>,
    namespace: Option<String>,
    uid: Option<String>,
    labels: Option<BTreeMap<String, String>>,
    annotations: Option<BTreeMap<String, String>>,
    managed_fields: Option<Vec<ManagedFields>>,
}

#[derive(Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ManagedFields {
    api_version: Option<String>,
    manager: Option<String>,
    time: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Applied {
    api_version: Option<String>,
}

impl From<RawObject> for ObjectRow {
    fn from(RawObject { metadata: raw }: RawObject) -> Self {
        let mut annotations = raw.annotations.unwrap_or_default();
        let applied = annotations
            .remove(LAST_APPLIED)
            .and_then(|manifest| serde_json::from_str::<Applied>(&manifest).ok())
            .and_then(|manifest| manifest.api_version);
        Self {
            metadata: ObjectMeta {
                name: raw.name,
                namespace: raw.namespace,
                uid: raw.uid,
                labels: raw.labels,
                annotations: Some(annotations),
                ..ObjectMeta::default()
            },
            managed: raw.managed_fields.unwrap_or_default(),
            applied,
        }
    }
}

/// The metadata of every object of each kind.
pub(super) async fn read(
    reader: &Reader,
    kinds: BTreeMap<String, &Kind>,
) -> Result<BTreeMap<String, Objects>, AppError> {
    let reads: Vec<_> = kinds
        .values()
        .map(|kind| {
            reader.list::<ObjectRow>(Query {
                area: FleetArea::ApiObjects,
                kind,
                format: Format::Metadata,
                params: ListParams::default(),
                max: MAX_OBJECTS,
                by_namespace: true,
            })
        })
        .collect();
    let lists = bounded_join_all(reads, MAX_KIND_READS).await;
    kinds
        .into_keys()
        .zip(lists)
        .map(|(key, list)| Ok((key, list?)))
        .collect()
}

/// The traces of `api_version` on `list`, capped, and how many objects have one.
pub(super) fn evidence(
    reader: &Reader,
    kind: &Kind,
    list: &Objects,
    api_version: &str,
) -> (Vec<FleetApiEvidence>, usize) {
    let mut found = Vec::new();
    let mut objects = 0;
    for row in &list.items {
        let managed = row
            .managed
            .iter()
            .filter(|fields| fields.api_version.as_deref() == Some(api_version))
            .map(|fields| {
                (
                    FleetApiEvidenceBasis::ManagedFields,
                    fields.manager.clone(),
                    fields.time.clone(),
                )
            });
        let applied = (row.applied.as_deref() == Some(api_version)).then_some((
            FleetApiEvidenceBasis::LastApplied,
            None,
            None,
        ));
        let mut traces = managed.chain(applied).peekable();
        if traces.peek().is_none() {
            continue;
        }
        objects += 1;
        let room = MAX_EVIDENCE.saturating_sub(found.len());
        found.extend(
            traces
                .take(room)
                .map(|(basis, manager, recorded_at)| FleetApiEvidence {
                    basis,
                    object: reader.object(kind, &row.metadata),
                    owner: owner(&row.metadata),
                    manager,
                    recorded_at,
                }),
        );
    }
    (found, objects)
}
