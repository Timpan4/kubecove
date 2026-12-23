//! What a Flux object reports it attempted and applied. An attempt is never presented as applied.
use super::object::{FluxObject, text};
use crate::models::{DeliveryEvidence, DeliveryRevision, DeliveryRevisionRole};
use serde_json::Value;

/// The attempted and applied revisions. `available` is the source's current artifact revision and
/// `source` its position, or `None` when only a source that was not used yet is known.
pub(super) fn reported(
    object: &FluxObject,
    available: Option<&str>,
    source: Option<usize>,
) -> Vec<DeliveryRevision> {
    let mut revisions = Vec::from_iter(attempted(object, available));
    revisions.extend(applied(object, available));
    for revision in &mut revisions {
        revision.source_index = source;
    }
    revisions
}

fn attempted(object: &FluxObject, available: Option<&str>) -> Option<DeliveryRevision> {
    object.text("/status/lastAttemptedRevision").map(|value| {
        // Set only for sources whose revision carries a digest.
        let digest = object.text("/status/lastAttemptedRevisionDigest");
        revision(
            DeliveryRevisionRole::Attempted,
            chart_revision(value, digest, available),
            object.reported("status.lastAttemptedRevision"),
        )
    })
}

fn applied(object: &FluxObject, available: Option<&str>) -> Option<DeliveryRevision> {
    if object.reference.kind == "HelmRelease" {
        deployed(object, available)
    } else {
        object.text("/status/lastAppliedRevision").map(|value| {
            revision(
                DeliveryRevisionRole::Applied,
                value.to_string(),
                object.reported("status.lastAppliedRevision"),
            )
        })
    }
}

fn revision(
    role: DeliveryRevisionRole,
    value: String,
    evidence: DeliveryEvidence,
) -> DeliveryRevision {
    DeliveryRevision {
        role,
        value,
        source_index: None,
        evidence,
    }
}

/// The newest deployed release. A rollback is a new release of the older chart, and a failed
/// upgrade leaves the release before it deployed.
fn deployed(object: &FluxObject, available: Option<&str>) -> Option<DeliveryRevision> {
    let (index, release) = object
        .data
        .pointer("/status/history")?
        .as_array()?
        .iter()
        .enumerate()
        .filter(|(_, release)| release["status"] == "deployed")
        .max_by_key(|(_, release)| release["version"].as_i64())?;
    let value = chart_revision(
        text(release, "/chartVersion")?,
        text(release, "/ociDigest"),
        available,
    );
    Some(revision(
        DeliveryRevisionRole::Applied,
        value,
        DeliveryEvidence {
            recorded_at: release
                .get("lastDeployed")
                .and_then(Value::as_str)
                .map(str::to_string),
            ..object.reported(&format!("status.history[{index}].chartVersion"))
        },
    ))
}

/// A chart version in the form its source reports revisions. For an OCI source,
/// helm-controller appends twelve digits of the digest to the version, as `1.2.3+0123456789ab`,
/// while the artifact is `1.2.3@sha256:...`. The digest decides whether they are the same.
fn chart_revision(version: &str, digest: Option<&str>, available: Option<&str>) -> String {
    let Some(digest) = digest.map(digest_of) else {
        return version.to_string();
    };
    if let Some(available) = available.filter(|available| digest_of(available) == digest) {
        return available.to_string();
    }
    let hex = digest.split_once(':').map_or(digest, |(_, hex)| hex);
    let version = version
        .split_once('+')
        .filter(|(_, metadata)| hex.starts_with(metadata))
        .map_or(version, |(version, _)| version);
    format!("{version}@{digest}")
}

fn digest_of(revision: &str) -> &str {
    revision
        .rsplit_once('@')
        .map_or(revision, |(_, digest)| digest)
}
