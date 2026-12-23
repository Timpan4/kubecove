//! What a Flux object reports it attempted and applied. An attempt is never presented as applied.
use super::object::{FluxObject, text};
use crate::commands::json::at;
use crate::models::{DeliveryEvidence, DeliveryRevision, DeliveryRevisionRole};
use serde_json::Value;
use std::borrow::Cow;

/// The attempted and applied revisions. `available` is the source's current artifact revision and
/// `source` its position, or `None` when only a source that was not used yet is known.
pub(in crate::commands::delivery) fn reported(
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

/// The revision of the last attempt, without its evidence.
pub(super) fn attempted_value<'a>(
    object: &'a FluxObject,
    available: Option<&str>,
) -> Option<Cow<'a, str>> {
    object.text("/status/lastAttemptedRevision").map(|value| {
        // Set only for sources whose revision carries a digest.
        let digest = object.text("/status/lastAttemptedRevisionDigest");
        chart_revision(value, digest, available)
    })
}

fn attempted(object: &FluxObject, available: Option<&str>) -> Option<DeliveryRevision> {
    attempted_value(object, available).map(|value| {
        revision(
            DeliveryRevisionRole::Attempted,
            value.into_owned(),
            object.reported("status.lastAttemptedRevision"),
        )
    })
}

/// The revision that is applied, without its evidence.
pub(super) fn applied_value<'a>(object: &'a FluxObject) -> Option<Cow<'a, str>> {
    if object.reference.kind == "HelmRelease" {
        release_revision(newest_deployed(object)?.1, None)
    } else {
        object
            .text("/status/lastAppliedRevision")
            .map(Cow::Borrowed)
    }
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
fn newest_deployed<'a>(object: &'a FluxObject) -> Option<(usize, &'a Value)> {
    at(&object.data, "/status/history")?
        .as_array()?
        .iter()
        .enumerate()
        .filter(|(_, release)| release["status"] == "deployed")
        .max_by_key(|(_, release)| release["version"].as_i64())
}

fn release_revision<'a>(release: &'a Value, available: Option<&str>) -> Option<Cow<'a, str>> {
    Some(chart_revision(
        text(release, "/chartVersion")?,
        text(release, "/ociDigest"),
        available,
    ))
}

fn deployed(object: &FluxObject, available: Option<&str>) -> Option<DeliveryRevision> {
    let (index, release) = newest_deployed(object)?;
    Some(revision(
        DeliveryRevisionRole::Applied,
        release_revision(release, available)?.into_owned(),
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
fn chart_revision<'a>(
    version: &'a str,
    digest: Option<&str>,
    available: Option<&str>,
) -> Cow<'a, str> {
    let Some(digest) = digest.map(digest_of) else {
        return Cow::Borrowed(version);
    };
    if let Some(available) = available.filter(|available| digest_of(available) == digest) {
        return Cow::Owned(available.to_string());
    }
    let hex = digest.split_once(':').map_or(digest, |(_, hex)| hex);
    let version = version
        .split_once('+')
        .filter(|(_, metadata)| hex.starts_with(metadata))
        .map_or(version, |(version, _)| version);
    Cow::Owned(format!("{version}@{digest}"))
}

fn digest_of(revision: &str) -> &str {
    revision
        .rsplit_once('@')
        .map_or(revision, |(_, digest)| digest)
}
