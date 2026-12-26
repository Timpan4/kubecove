//! One context against the baseline the user chose. `src/lib/fleet-compare.ts` mirrors this.

use super::{FleetArea, FleetContextReport, FleetCoverageState};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FleetDifferenceTopic {
    Kubernetes,
    Kubelet,
    AddOn,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FleetDifferenceState {
    Same,
    Different,
    OnlyBaseline,
    OnlyContext,
    /// A missing read could change the answer.
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FleetDifference {
    pub topic: FleetDifferenceTopic,
    pub label: String,
    /// Every version found, joined with a comma.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<String>,
    pub state: FleetDifferenceState,
}

/// What one side knows about one row.
#[derive(Clone, Default)]
struct Side {
    present: bool,
    /// Every read behind the row answered, so a missing row is an absence.
    complete: bool,
    /// `None` when one of the workloads has no readable version.
    versions: Option<BTreeSet<String>>,
}

impl Side {
    fn text(&self) -> Option<String> {
        let versions = self.versions.as_ref().filter(|found| !found.is_empty())?;
        Some(versions.iter().cloned().collect::<Vec<_>>().join(", "))
    }
}

/// Whether `other` runs a version that `side` certainly lacks. An incomplete side could run it
/// where nobody read.
fn lacks(side: &Side, own: &BTreeSet<String>, other: &BTreeSet<String>) -> bool {
    side.complete && !other.is_subset(own)
}

fn state(baseline: &Side, context: &Side) -> FleetDifferenceState {
    match (baseline.present, context.present) {
        (true, false) if context.complete => FleetDifferenceState::OnlyBaseline,
        (false, true) if baseline.complete => FleetDifferenceState::OnlyContext,
        (true, true) => match (&baseline.versions, &context.versions) {
            (Some(left), Some(right))
                if lacks(baseline, left, right) || lacks(context, right, left) =>
            {
                FleetDifferenceState::Different
            }
            (Some(_), Some(_)) if baseline.complete && context.complete => {
                FleetDifferenceState::Same
            }
            _ => FleetDifferenceState::Unknown,
        },
        _ => FleetDifferenceState::Unknown,
    }
}

fn row(
    topic: FleetDifferenceTopic,
    label: &str,
    baseline: &Side,
    context: &Side,
) -> FleetDifference {
    FleetDifference {
        topic,
        label: label.to_owned(),
        baseline: baseline.text(),
        context: context.text(),
        state: state(baseline, context),
    }
}

fn complete(report: &FleetContextReport, area: FleetArea) -> bool {
    report
        .coverage
        .iter()
        .any(|entry| entry.area == area && entry.state == FleetCoverageState::Complete)
}

fn kubernetes(report: &FleetContextReport) -> Side {
    Side {
        present: report.version.is_some(),
        // A context always has a version, so a missing one is never an absence.
        complete: report.version.is_some(),
        versions: report
            .version
            .as_ref()
            .map(|version| BTreeSet::from([version.git_version.clone()])),
    }
}

fn kubelets(report: &FleetContextReport) -> Side {
    let nodes = report.nodes.as_ref().filter(|nodes| nodes.total > 0);
    Side {
        present: nodes.is_some(),
        complete: nodes.is_some() && complete(report, FleetArea::Nodes),
        versions: nodes.map(|nodes| {
            nodes
                .kubelet_versions
                .iter()
                .map(|entry| entry.version.clone())
                .collect()
        }),
    }
}

/// Add-ons by ID, with their name.
fn add_ons(report: &FleetContextReport) -> BTreeMap<&str, (&str, Side)> {
    let complete = complete(report, FleetArea::Workloads);
    let mut found: BTreeMap<&str, (&str, Side)> = BTreeMap::new();
    for add_on in &report.add_ons {
        let (_, side) = found.entry(&add_on.id).or_insert_with(|| {
            let side = Side {
                present: true,
                complete,
                versions: Some(BTreeSet::new()),
            };
            (add_on.name.as_str(), side)
        });
        match (&add_on.version, &mut side.versions) {
            (Some(version), Some(versions)) => {
                versions.insert(version.clone());
            }
            (None, versions) => *versions = None,
            (Some(_), None) => {}
        }
    }
    found
}

/// Compares versions only. Counts depend on what each context runs, so they are not differences.
pub fn compare_fleet(
    baseline: &FleetContextReport,
    context: &FleetContextReport,
) -> Vec<FleetDifference> {
    use FleetDifferenceTopic::{AddOn, Kubelet, Kubernetes};
    let mut rows = vec![
        row(
            Kubernetes,
            "Kubernetes",
            &kubernetes(baseline),
            &kubernetes(context),
        ),
        row(Kubelet, "Kubelet", &kubelets(baseline), &kubelets(context)),
    ];
    let (left, right) = (add_ons(baseline), add_ons(context));
    let absent = |report| Side {
        complete: complete(report, FleetArea::Workloads),
        ..Side::default()
    };
    let (no_left, no_right) = (absent(baseline), absent(context));
    let ids: BTreeSet<&str> = left.keys().chain(right.keys()).copied().collect();
    for id in ids {
        let (left, right) = (left.get(id), right.get(id));
        let name = left.or(right).map_or(id, |(name, _)| *name);
        rows.push(row(
            AddOn,
            name,
            left.map_or(&no_left, |(_, side)| side),
            right.map_or(&no_right, |(_, side)| side),
        ));
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn report(version: Option<&str>, workloads: &str, add_ons: &[(&str, Option<&str>)]) -> Value {
        let add_ons: Vec<Value> = add_ons
            .iter()
            .map(|(id, version)| {
                json!({
                    "id": id, "name": id, "version": version, "versionSource": "imageTag",
                    "workload": {
                        "object": { "cluster": "c", "kind": "Deployment", "name": id },
                        "available": 1, "desired": 1, "state": "available",
                    },
                })
            })
            .collect();
        json!({
            "cluster": "c", "readAt": "2026-12-24T10:00:00Z",
            "version": version.map(|version| json!({ "gitVersion": version })),
            "workloads": { "available": 0, "unavailable": 0, "scaledToZero": 0, "unknown": 0 },
            "addOns": add_ons, "certificates": [], "findings": [],
            "findingsOmitted": 0, "certificatesOmitted": 0,
            "coverage": [{ "area": "workloads", "state": workloads }], "gaps": [],
        })
    }

    fn states(baseline: Value, context: Value) -> Vec<(String, FleetDifferenceState)> {
        let read = |value| serde_json::from_value(value).expect("a report");
        compare_fleet(&read(baseline), &read(context))
            .into_iter()
            .map(|row| (row.label, row.state))
            .collect()
    }

    // Failure mode: a denied namespace makes an add-on look absent, or an unread version equal.
    #[test]
    fn a_missing_read_is_neither_equal_nor_absent() {
        use FleetDifferenceState::{Different, OnlyBaseline, Same, Unknown};
        let baseline = || {
            let add_ons = [("coredns", Some("1.12.0")), ("traefik", Some("3.5.0"))];
            report(Some("v1.34.2"), "complete", &add_ons)
        };
        let full = report(Some("v1.33.1"), "complete", &[("coredns", Some("1.12.0"))]);
        assert_eq!(
            states(baseline(), full),
            [
                ("Kubernetes".into(), Different),
                ("Kubelet".into(), Unknown),
                ("coredns".into(), Same),
                ("traefik".into(), OnlyBaseline),
            ]
        );
        let partial = report(None, "partial", &[("coredns", None)]);
        assert!(
            states(baseline(), partial)
                .iter()
                .all(|(_, state)| *state == Unknown)
        );
    }

    // Failure mode: a version that only the unread part of a context runs reads as a difference.
    #[test]
    fn a_partial_side_differs_only_by_a_version_the_complete_side_lacks() {
        use FleetDifferenceState::{Different, Unknown};
        let some = |workloads, versions: &[&'static str]| {
            let add_ons: Vec<_> = versions.iter().map(|own| ("traefik", Some(*own))).collect();
            report(Some("v1"), workloads, &add_ons)
        };
        for (partial, other, coverage, expected) in [
            (vec!["2"], vec!["2", "3"], "complete", Unknown),
            (vec!["1", "2"], vec!["2", "3"], "complete", Different),
            (vec!["2"], vec!["3"], "partial", Unknown),
        ] {
            let sides = || (some("partial", &partial), some(coverage, &other));
            let (left, right) = sides();
            assert_eq!(states(left, right)[2].1, expected, "{partial:?} {other:?}");
            let (left, right) = sides();
            assert_eq!(states(right, left)[2].1, expected, "{other:?} {partial:?}");
        }
    }

    // Failure mode: an add-on that runs two versions during an upgrade shows one of them as equal.
    #[test]
    fn mixed_versions_differ_from_one_version() {
        let baseline = report(Some("v1"), "complete", &[("coredns", Some("1.12.0"))]);
        let mixed = [("coredns", Some("1.12.0")), ("coredns", Some("1.11.0"))];
        let rows = states(baseline, report(Some("v1"), "complete", &mixed));
        assert_eq!(rows[2].1, FleetDifferenceState::Different);
    }
}
