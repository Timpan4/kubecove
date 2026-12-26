//! The `crds` directory of a chart. Helm creates these CRDs in an install and never changes or
//! deletes them.
use super::{
    ReviewedCrd,
    live::Cluster,
    objects::{CRD, kind_of, text},
    write::{Change, Expected, Identity, Verdict, Write, content},
};
use crate::commands::helm::sensitive::Sensitive;
use crate::models::{AppError, HelmCrdEffect, HelmCrdState, HelmOperationKind};
use kube::Client;
use serde_json::Value;
use std::fmt::Write as _;

const GROUP: &str = "apiextensions.k8s.io/";
/// How many refused objects a reason names.
const NAMED: usize = 5;

fn is_definition(object: &Value) -> bool {
    kind_of(object) == CRD && text(object, "/apiVersion").starts_with(GROUP)
}

/// Helm would create any object of the `crds` directory, and no uninstall would delete it again.
/// Only a CRD is reviewed as one, so any other object stops the operation.
pub(super) fn foreign(crds: &[Value]) -> Option<String> {
    let foreign: Vec<_> = crds
        .iter()
        .filter(|object| !is_definition(object))
        .map(|object| match kind_of(object) {
            "" => "an object without a kind".to_owned(),
            kind => format!("{kind} {}", text(object, "/metadata/name")),
        })
        .collect();
    if foreign.is_empty() {
        return None;
    }
    let mut names = foreign[..foreign.len().min(NAMED)].join(", ");
    if foreign.len() > NAMED {
        let _ = write!(names, " and {} more", foreign.len() - NAMED);
    }
    Some(format!(
        "The chart's crds directory holds objects other than CRDs: {names}. KubeCove creates only CRDs from it."
    ))
}

/// The same rule for the request itself, right before it is sent.
pub(super) fn refusal(write: &Write) -> Option<String> {
    let allowed = matches!(&write.change, Change::Create(object) if is_definition(object))
        && GROUP.strip_suffix('/') == Some(write.target.resource.group.as_str())
        && write.target.resource.kind == CRD;
    (!allowed).then(|| {
        format!(
            "{} is not a CRD, so it was not created.",
            write.target.title()
        )
    })
}

#[derive(Default)]
pub(super) struct Crds {
    pub(super) shown: Vec<HelmCrdEffect>,
    pub(super) reviewed: Vec<ReviewedCrd>,
    pub(super) expected: Vec<Expected>,
    /// Why Kubernetes refuses to create one.
    pub(super) blocked: Option<String>,
}

pub(super) async fn review(
    client: &Client,
    cluster: &Cluster,
    crds: &[Value],
    operation: HelmOperationKind,
    sensitive: &Sensitive,
) -> Result<Crds, AppError> {
    let mut result = Crds::default();
    for (index, crd) in crds.iter().enumerate() {
        let id = format!("crd-{}", index + 1);
        let name = text(crd, "/metadata/name").to_owned();
        let mut write = None;
        let mut failure = None;
        let state = match cluster
            .target(crd)
            .and_then(|target| Ok((cluster.find(&target)?, target)))
        {
            Err(reason) => {
                failure = Some(reason);
                HelmCrdState::Unavailable
            }
            Ok((Some(live), target)) => {
                let same = covers(&content(live)?["spec"], &crd["spec"]);
                result.expected.push(Expected {
                    identity: Some(Identity::of(live)?),
                    target,
                });
                if same || operation == HelmOperationKind::Uninstall {
                    HelmCrdState::Kept
                } else {
                    HelmCrdState::Differs
                }
            }
            // Nothing needs it any more.
            Ok((None, _)) if operation == HelmOperationKind::Uninstall => continue,
            Ok((None, target)) if operation == HelmOperationKind::Install => {
                let create = Write {
                    target: target.clone(),
                    change: Change::Create(crd.clone()),
                    live: None,
                    after: None,
                    checked: true,
                };
                match create.examine(client).await? {
                    Verdict::Ready(_) => {
                        result.expected.push(Expected {
                            target,
                            identity: None,
                        });
                        write = Some(create);
                        HelmCrdState::Create
                    }
                    Verdict::Refused(refusal) => {
                        failure = Some(refusal.reason);
                        HelmCrdState::Unavailable
                    }
                }
            }
            Ok((None, _)) => HelmCrdState::Missing,
        };
        let failure = failure.map(|reason| sensitive.text(&reason));
        result.shown.push(HelmCrdEffect {
            id: id.clone(),
            effect: failure
                .clone()
                .unwrap_or_else(|| effect(state, operation).to_owned()),
            name: name.clone(),
            state,
        });
        if operation == HelmOperationKind::Install
            && let Some(reason) = failure
        {
            result
                .blocked
                .get_or_insert_with(|| format!("CustomResourceDefinition {name}: {reason}"));
        }
        result.reviewed.push(ReviewedCrd { id, name, write });
    }
    Ok(result)
}

fn effect(state: HelmCrdState, operation: HelmOperationKind) -> &'static str {
    match (state, operation) {
        (HelmCrdState::Create, _) => {
            "Create this CRD before everything else. An uninstall does not delete it."
        }
        (HelmCrdState::Kept, HelmOperationKind::Uninstall) => {
            "This CRD stays in the cluster. Helm does not delete CRDs of the crds directory."
        }
        (HelmCrdState::Kept, HelmOperationKind::Upgrade) => {
            "This CRD exists. Helm does not change CRDs in an upgrade."
        }
        (HelmCrdState::Kept, _) => "This CRD exists. Helm does not change it.",
        (HelmCrdState::Differs, _) => {
            "The chart has another version of this CRD than the cluster. Helm does not change it."
        }
        (HelmCrdState::Missing, _) => {
            "The chart needs this CRD, and this operation does not create it."
        }
        (HelmCrdState::Unavailable, _) => "This CRD could not be checked.",
    }
}

/// Whether the live value has everything that the chart sets. The server adds defaults to it.
fn covers(live: &Value, chart: &Value) -> bool {
    match (live, chart) {
        (_, Value::Null) => true,
        (Value::Object(live), Value::Object(chart)) => chart
            .iter()
            .all(|(key, value)| covers(live.get(key).unwrap_or(&Value::Null), value)),
        (Value::Array(live), Value::Array(chart)) => {
            live.len() == chart.len()
                && live
                    .iter()
                    .zip(chart)
                    .all(|(live, chart)| covers(live, chart))
        }
        // The server drops an empty value.
        (Value::Null, Value::Object(chart)) => chart.is_empty(),
        (Value::Null, Value::Array(chart)) => chart.is_empty(),
        (Value::Null, Value::Bool(false)) => true,
        (Value::Null, Value::String(chart)) => chart.is_empty(),
        (live, chart) => live == chart,
    }
}
