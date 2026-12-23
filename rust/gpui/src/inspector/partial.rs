//! The badge beside a diagnosis heading when evidence is missing. `src/lib/partial-evidence.ts`
//! writes the same labels. The gaps themselves are explained in the section below.
use crate::targets::TestSupportExt;
use crate::ui;
use gpui_kit::{IntoElement, prelude::*};
use kubecove_lib::models::{
    DeliveryGap, DeliveryGapReason, RolloutGap, RolloutGapStatus, StorageDiagnosis,
};

const DENIED: &str = "denied";
const NOT_READ: &str = "not read";
const TRUNCATED: &str = "truncated";

/// The lists a workload diagnosis names at the start of a gap's message.
const LISTS: [&str; 7] = [
    "Events",
    "Nodes",
    "Pods",
    "ReplicaSets",
    "Jobs",
    "HorizontalPodAutoscalers",
    "Claims",
];

/// `gaps` holds what each gap was about, or `None` for a gap that is not one failed read.
fn label(gaps: &[Option<String>]) -> Option<String> {
    let first = gaps.first()?;
    Some(match first {
        Some(what) if gaps.iter().all(|gap| gap == first) => format!("Partial · {what}"),
        _ => "Partial".to_owned(),
    })
}

fn unread(what: &str, state: &str) -> String {
    format!("{what} {state}")
}

pub(super) fn rollout(gaps: &[RolloutGap]) -> Option<String> {
    let gaps: Vec<_> = gaps
        .iter()
        .map(|gap| {
            let state = match gap.status {
                RolloutGapStatus::Denied => DENIED,
                RolloutGapStatus::Failed => NOT_READ,
                RolloutGapStatus::Truncated => TRUNCATED,
                RolloutGapStatus::Missing => return None,
            };
            Some(unread(&format!("{}s", gap.kind), state))
        })
        .collect();
    label(&gaps)
}

pub(super) fn workload(gaps: &[DeliveryGap]) -> Option<String> {
    let gaps: Vec<_> = gaps
        .iter()
        .map(|gap| {
            let state = match gap.reason {
                DeliveryGapReason::Denied => DENIED,
                DeliveryGapReason::Unavailable => NOT_READ,
                DeliveryGapReason::Truncated => TRUNCATED,
                DeliveryGapReason::Missing | DeliveryGapReason::NotReported => return None,
            };
            if let Some(object) = &gap.object {
                return Some(unread(&object.kind, state));
            }
            let (subject, _) = gap.message.split_once(": ")?;
            let list = subject
                .split([' ', ','])
                .find(|word| LISTS.contains(word))?;
            Some(unread(list, state))
        })
        .collect();
    label(&gaps)
}

fn storage_subject(label: &str) -> Option<&'static str> {
    if label.ends_with(" Events") {
        Some("Events")
    } else if label.starts_with("Pods ") {
        Some("Pods")
    } else if label.starts_with("PersistentVolumeClaim ") {
        Some("PersistentVolumeClaims")
    } else if label.starts_with("PersistentVolume ") {
        Some("PersistentVolumes")
    } else {
        label.contains("StorageClass").then_some("StorageClasses")
    }
}

pub(super) fn storage(diagnosis: &StorageDiagnosis) -> Option<String> {
    let rows = diagnosis.claims.iter().flat_map(|claim| &claim.unknown);
    let mut gaps: Vec<_> = rows
        .map(|row| {
            let state = if row.value.starts_with("Permission denied") {
                DENIED
            } else if row.value.starts_with("Only part") {
                TRUNCATED
            } else {
                NOT_READ
            };
            storage_subject(&row.label).map(|what| unread(what, state))
        })
        .collect();
    if diagnosis.omitted_claims > 0 {
        gaps.push(Some(unread("Claims", TRUNCATED)));
    }
    label(&gaps)
}

pub(super) fn badge(id: &'static str, label: String) -> impl IntoElement + use<> {
    ui::outline_badge(label.clone())
        .border_dashed()
        .id(id)
        .test_support()
        .aria_label(label)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    // The cases of `partial-evidence.test.ts`.

    #[test]
    fn a_workload_diagnosis_names_the_one_read_that_is_missing() {
        let partial = |gaps: Value| {
            let gaps: Vec<DeliveryGap> = serde_json::from_value(gaps).unwrap();
            workload(&gaps)
        };
        let named = |text: &str| Some(text.to_owned());
        let nodes = json!({"reason": "denied", "message": "Nodes: you have no permission."});
        assert_eq!(partial(json!([])), None);
        assert_eq!(partial(json!([nodes])), named("Partial · Nodes denied"));
        assert_eq!(
            partial(json!([{"reason": "unavailable", "message": "Nodes: the read failed."}])),
            named("Partial · Nodes not read")
        );
        assert_eq!(
            partial(json!([{
                "reason": "truncated",
                "message": "Pods in all namespaces, for the requests on each node: more than 5000 exist, so they are not summed."
            }])),
            named("Partial · Pods truncated")
        );
        assert_eq!(
            partial(json!([{
                "reason": "denied",
                "message": "FailedScheduling Events of Pod web-1: you have no permission."
            }])),
            named("Partial · Events denied")
        );
        assert_eq!(
            partial(json!([{
                "reason": "denied",
                "message": "ResourceQuota compute: you have no permission.",
                "object": {"cluster": "c", "kind": "ResourceQuota", "name": "compute"}
            }])),
            named("Partial · ResourceQuota denied")
        );
        assert_eq!(
            partial(json!([
                nodes,
                {"reason": "denied", "message": "HorizontalPodAutoscalers: you have no permission."}
            ])),
            named("Partial")
        );
        // These are not one failed read, so no kind is blamed.
        for (reason, message) in [
            (
                "missing",
                "1 of 2 failed Pods no longer exist. Their exit codes and logs are gone from the cluster.",
            ),
            ("truncated", "Showing the 5 newest of 9 Pods with failures."),
            (
                "unavailable",
                "Pod requests: an amount in the Pod spec could not be parsed.",
            ),
        ] {
            assert_eq!(
                partial(json!([{"reason": reason, "message": message}])),
                named("Partial")
            );
        }
    }

    #[test]
    fn a_rollout_diagnosis_names_the_kind_it_could_not_read() {
        let partial = |gaps: &[(&str, RolloutGapStatus)]| {
            let gaps: Vec<_> = gaps
                .iter()
                .map(|(kind, status)| RolloutGap {
                    kind: (*kind).to_owned(),
                    status: *status,
                    message: String::new(),
                })
                .collect();
            rollout(&gaps)
        };
        let named = |text: &str| Some(text.to_owned());
        assert_eq!(partial(&[]), None);
        assert_eq!(
            partial(&[("Event", RolloutGapStatus::Denied)]),
            named("Partial · Events denied")
        );
        assert_eq!(
            partial(&[("ReplicaSet", RolloutGapStatus::Failed)]),
            named("Partial · ReplicaSets not read")
        );
        assert_eq!(
            partial(&[
                ("ReplicaSet", RolloutGapStatus::Denied),
                ("Event", RolloutGapStatus::Denied)
            ]),
            named("Partial")
        );
        assert_eq!(
            partial(&[("ReplicaSet", RolloutGapStatus::Missing)]),
            named("Partial")
        );
    }

    #[test]
    fn a_storage_diagnosis_names_one_kind_across_its_claims() {
        let object = json!({
            "apiVersion": "v1", "kind": "PersistentVolumeClaim", "namespace": "n", "name": "data", "uid": null
        });
        let partial = |claims: &[&[(&str, &str)]], omitted: usize| {
            let claims: Vec<_> = claims
                .iter()
                .map(|unknown| {
                    let unknown: Vec<_> = unknown
                        .iter()
                        .map(|(label, value)| json!({"label": label, "value": value}))
                        .collect();
                    json!({
                        "claim": {"object": object, "state": "read"}, "phase": "Bound",
                        "binding": "unverified", "findings": [], "configured": [], "observed": [],
                        "unknown": unknown, "volume": null, "storageClass": null, "consumers": [],
                        "consumersState": "read", "events": []
                    })
                })
                .collect();
            let diagnosis = json!({
                "cluster": "c", "subject": object, "readAt": "", "claims": claims, "omittedClaims": omitted
            });
            storage(&serde_json::from_value(diagnosis).unwrap())
        };
        let named = |text: &str| Some(text.to_owned());
        let volume = [(
            "PersistentVolume pv-a",
            "Permission denied to get persistentvolumes.",
        )];
        assert_eq!(partial(&[&[]], 0), None);
        assert_eq!(
            partial(&[&volume, &volume], 0),
            named("Partial · PersistentVolumes denied")
        );
        assert_eq!(
            partial(
                &[&[
                    ("Claim Events", "Could not list events."),
                    ("Mount Events", "Could not list events.")
                ]],
                0
            ),
            named("Partial · Events not read")
        );
        assert_eq!(
            partial(
                &[&[(
                    "Pods using the claim",
                    "Only part of the pods list was read."
                )]],
                0
            ),
            named("Partial · Pods truncated")
        );
        assert_eq!(
            partial(
                &[&[(
                    "PersistentVolumeClaim data",
                    "Permission denied to get persistentvolumeclaims."
                )]],
                0
            ),
            named("Partial · PersistentVolumeClaims denied")
        );
        assert_eq!(
            partial(
                &[&[(
                    "Default StorageClass",
                    "Permission denied to list storageclasses."
                )]],
                0
            ),
            named("Partial · StorageClasses denied")
        );
        assert_eq!(
            partial(
                &[
                    &volume,
                    &[(
                        "StorageClass fast",
                        "Permission denied to get storageclasses."
                    )]
                ],
                0
            ),
            named("Partial")
        );
        assert_eq!(partial(&[&[]], 3), named("Partial · Claims truncated"));
    }
}
