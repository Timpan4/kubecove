//! Late and slow reconciliations, and the sources that fail.
use super::objects::{GENERATOR, HELM, KUSTOMIZE, Objects, SOURCE};
use super::references;
use crate::commands::delivery::flux::object::FluxObject;
use crate::commands::json::at;
use crate::models::{
    DeliveryObjectRef, FluxReconciliationLatency, FluxSourceFailure, GitOpsDependents,
    GitOpsHiddenObjects, GitOpsReadGap, GitOpsReadOutcome,
};
use chrono::{DateTime, Utc};
use jiff::SignedDuration;
use serde_json::Value;
use std::cmp::Reverse;
use std::collections::BTreeMap;

/// Rows for objects that are on time. Every overdue one is listed.
const MAX_ON_TIME: usize = 50;

const SOURCES: [&str; 6] = [
    "GitRepository",
    "OCIRepository",
    "HelmRepository",
    "HelmChart",
    "Bucket",
    "ExternalArtifact",
];
/// The kinds that use a source.
const CONSUMERS: [(&str, &str); 5] = [
    (KUSTOMIZE, "Kustomization"),
    (HELM, "HelmRelease"),
    (SOURCE, "HelmChart"),
    (GENERATOR, "ArtifactGenerator"),
    ("image.toolkit.fluxcd.io", "ImageUpdateAutomation"),
];

struct Finished<'a> {
    at: DateTime<Utc>,
    text: &'a str,
    duration: Option<&'a str>,
}

/// The last reconciliation in `status.history`, successful or not. Only a Kustomization of Flux
/// 2.7 or later has it. No other time in a status moves with each reconciliation.
fn finished<'a>(object: &'a FluxObject<'_>) -> Option<Finished<'a>> {
    at(&object.data, "/status/history")?
        .as_array()?
        .iter()
        .filter_map(|entry| {
            let text = entry.get("lastReconciled")?.as_str()?;
            Some(Finished {
                at: DateTime::parse_from_rfc3339(text).ok()?.to_utc(),
                text,
                duration: entry.get("lastReconciledDuration").and_then(Value::as_str),
            })
        })
        .max_by_key(|finished| finished.at)
}

/// A Go duration such as `1h30m` or `2.8s`, in milliseconds.
fn milliseconds(duration: &str) -> Option<i128> {
    Some(duration.parse::<SignedDuration>().ok()?.as_millis())
}

/// The overdue Kustomizations, then the slowest ones, and a gap for those that report no time. A
/// suspended one is not expected to reconcile.
pub(super) fn latency(
    objects: &Objects,
    now: DateTime<Utc>,
) -> (Vec<FluxReconciliationLatency>, Option<GitOpsReadGap>) {
    let mut unreported = 0_usize;
    let mut rows = Vec::new();
    for object in objects.of("Kustomization") {
        if object.suspended() {
            continue;
        }
        let Some(last) = finished(object) else {
            unreported += 1;
            continue;
        };
        let interval = object.text("/spec/interval");
        let elapsed = i128::from((now - last.at).num_milliseconds());
        let overdue = interval
            .and_then(milliseconds)
            .is_some_and(|interval| elapsed > interval * 2);
        let took = last.duration.and_then(milliseconds).unwrap_or(0);
        rows.push((
            took,
            FluxReconciliationLatency {
                object: object.reference.clone(),
                interval: interval.map(str::to_owned),
                last_reconciled_at: Some(last.text.to_owned()),
                duration: last.duration.map(str::to_owned),
                overdue,
            },
        ));
    }
    rows.sort_by_key(|(took, row)| (Reverse(row.overdue), Reverse(*took)));
    let overdue = rows.iter().filter(|(_, row)| row.overdue).count();
    rows.truncate(overdue + MAX_ON_TIME);
    let gap = (unreported > 0).then(|| GitOpsReadGap {
        permission: match unreported {
            1 => "read the last reconciliation of 1 Kustomization".to_owned(),
            _ => format!("read the last reconciliation of {unreported} Kustomizations"),
        },
        namespace: None,
        outcome: GitOpsReadOutcome::Failed,
    });
    (rows.into_iter().map(|(_, row)| row).collect(), gap)
}

/// Sources whose controller reports a failure for the current spec.
pub(super) fn source_failures(objects: &Objects) -> Vec<FluxSourceFailure> {
    let consumers = consumers(objects);
    let complete = CONSUMERS
        .into_iter()
        .all(|(group, kind)| objects.complete(group, kind));
    SOURCES
        .into_iter()
        .flat_map(|kind| objects.of(kind))
        .filter(|source| !source.suspended())
        .filter_map(|source| {
            let ready = source.ready()?;
            if !ready.is("False") || ready.covers_spec() == Some(false) {
                return None;
            }
            let reference = &source.reference;
            let key = (
                reference.kind.as_str(),
                reference.namespace.as_deref().unwrap_or_default(),
                reference.name.as_str(),
            );
            Some(FluxSourceFailure {
                object: reference.clone(),
                message: if ready.message.is_empty() {
                    ready.reason.to_string()
                } else {
                    ready.message.to_string()
                },
                since: ready.evidence().recorded_at,
                dependents: GitOpsDependents {
                    objects: consumers.get(&key).cloned().unwrap_or_default(),
                    hidden: (!complete).then(|| GitOpsHiddenObjects {
                        count: None,
                        message: "More objects may use it, because not all could be read."
                            .to_owned(),
                    }),
                },
            })
        })
        .collect()
}

type SourceKey<'a> = (&'a str, &'a str, &'a str);

/// The objects that use each source, by its kind, namespace and name.
fn consumers(objects: &Objects) -> BTreeMap<SourceKey<'_>, Vec<DeliveryObjectRef>> {
    let mut found: BTreeMap<SourceKey<'_>, Vec<DeliveryObjectRef>> = BTreeMap::new();
    for object in CONSUMERS.into_iter().flat_map(|(_, kind)| objects.of(kind)) {
        let mut used: Vec<SourceKey<'_>> = references::of(object)
            .into_iter()
            .map(|reference| (reference.kind, reference.namespace, reference.name))
            .collect();
        // The chart that Flux made from the release's own template.
        used.extend(
            object
                .text("/status/helmChart")
                .and_then(|chart| chart.split_once('/'))
                .map(|(namespace, name)| ("HelmChart", namespace, name)),
        );
        used.sort_unstable();
        used.dedup();
        for key in used {
            if SOURCES.contains(&key.0) {
                found.entry(key).or_default().push(object.reference.clone());
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::milliseconds;

    // Failure mode: an interval KubeCove cannot read makes an object look on time.
    #[test]
    fn go_durations_are_read() {
        for (text, expected) in [
            ("5m", 300_000),
            ("10m0s", 600_000),
            ("1h30m", 5_400_000),
            ("1h0m0.5s", 3_600_500),
            ("2.818583s", 2_818),
            ("250ms", 250),
        ] {
            assert_eq!(milliseconds(text), Some(expected), "{text}");
        }
        assert_eq!(milliseconds("often"), None);
    }
}
