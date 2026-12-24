//! What a Flux object reports it attempted and applied. An attempt is never presented as applied.
use super::object::{FluxObject, text};
use crate::commands::json::at;
use crate::models::{DeliveryEvidence, DeliveryRevision, DeliveryRevisionRole};
use serde_json::Value;
use std::borrow::Cow;

/// The attempted and applied revisions. `available` is the source's current artifact revision and
/// `source` its position, or `None` when only a source that was not used yet is known. A revision
/// that may be of an earlier source gets no position.
pub(in crate::commands::delivery) fn reported(
    object: &FluxObject,
    available: Option<&str>,
    source: Option<usize>,
) -> Vec<DeliveryRevision> {
    let helm = object.reference.kind == "HelmRelease";
    // The trace reports a hold on its own. Suspending alone does not change the source.
    let attempt = source.filter(|_| !helm || object.suspended() || attempted_spec(object));
    let release = attempt.filter(|_| !helm || made_by_last_attempt(object));
    // A suspended release can have moved to another chart since. Unlike a changed template, only a
    // digest shows that then, because two charts can have one version.
    let moved = helm && object.data.pointer("/spec/chartRef").is_some() && !attempted_spec(object);
    let at = |source_index: Option<usize>| {
        move |revision: DeliveryRevision| DeliveryRevision {
            source_index: source_index.filter(|_| !moved || revision.value.contains('@')),
            ..revision
        }
    };
    let attempted = attempted(object, available).map(at(attempt));
    let applied = applied(object, available).map(at(release));
    attempted.into_iter().chain(applied).collect()
}

/// Whether the last attempt of a `HelmRelease` was for its current spec. Flux also marks a
/// generation observed when it refuses the source, without attempting a release.
pub(in crate::commands::delivery) fn attempted_spec(object: &FluxObject) -> bool {
    at(&object.data, "/status/lastAttemptedGeneration")
        .and_then(Value::as_i64)
        .is_none_or(|attempted| attempted >= object.generation())
}

/// Whether the deployed release is the result of the last attempt. After a failed upgrade it is
/// from an earlier one, and no snapshot in the history names the source it came from. The failure
/// counters do not say so, because an upgrade that succeeds on a retry keeps them.
pub(in crate::commands::delivery) fn made_by_last_attempt(object: &FluxObject) -> bool {
    let Some((_, release)) = newest_deployed(object) else {
        return false;
    };
    let newest = at(&object.data, "/status/history")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .all(|other| other["version"].as_i64() <= release["version"].as_i64());
    let failed = object
        .condition("Released")
        .is_some_and(|released| released.is("False"))
        || object.condition("Remediated").is_some();
    let attempted = |field: &str, deployed: &str| {
        let attempted = object.text(field);
        attempted.is_none_or(|attempted| Some(attempted) == text(release, deployed))
    };
    newest
        && !failed
        && attempted("/status/lastAttemptedRevision", "/chartVersion")
        && attempted("/status/lastAttemptedConfigDigest", "/configDigest")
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
