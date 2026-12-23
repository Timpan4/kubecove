//! What produced an Application: the `ApplicationSet` that owns it, or the Application that
//! manages it (app-of-apps), upward to the top. Checked against the Argo CD v3.6.7 source.
//!
//! An owner reference and a managed resource are different evidence. The first names a parent by
//! UID, the second is the parent's own report of a child by name.
use super::super::{evidence, read_gap, redact::without_credentials};
use super::report::{Report, application_set_owner, claims, object_ref, text};
use super::{GROUP, find_application, glob, requested};
use crate::commands::delivery::ControllerQuery;
use crate::commands::gitops_crd::{find_discovered_api_resource, get_crd_object};
use crate::models::{
    AppError, AppErrorKind, DeliveryBasis, DeliveryClaim, DeliveryClaimConfirmation,
    DeliveryController, DeliveryDestinationState, DeliveryEvidence, DeliveryGap, DeliveryGapReason,
    DeliveryGenerator, DeliveryObjectRef, DeliveryOverwrite, DeliveryOverwriteEffect,
    DeliveryParent, DeliveryParentRelation, DeliveryProvider,
};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::ObjectMeta;
use kube::Client;
use kube::api::{ApiResource, DynamicObject};
use serde_json::Value;
use std::collections::VecDeque;

/// Levels of parents read above the Application.
const MAX_DEPTH: usize = 5;
/// Parents read in all, for an Application that several others claim.
const MAX_PARENTS: usize = 10;

/// An Application or `ApplicationSet` whose parents are still to be read.
struct Node {
    object: DeliveryObjectRef,
    metadata: ObjectMeta,
    /// This object and the ones below it, down to the traced Application.
    trail: Vec<DeliveryObjectRef>,
}

/// A parent as read, with its metadata when it is established and can be followed upward.
struct Found {
    parent: DeliveryParent,
    metadata: Option<ObjectMeta>,
    gaps: Vec<DeliveryGap>,
}

/// Adds the parents of `app` to its report and confirms the claims in `managed_by` by them.
pub(super) async fn attach(
    client: &Client,
    resources: &[ApiResource],
    app: &DynamicObject,
    controller: &mut DeliveryController,
) -> Result<(), AppError> {
    let (parents, gaps) = parents(client, resources, &controller.object, &app.metadata).await?;
    for claim in &mut controller.managed_by {
        if let Some(parent) = parents
            .iter()
            .find(|parent| parent.evidence.contains(&claim.evidence))
        {
            claim.confirmation = parent.confirmation;
        }
    }
    controller.gaps.extend(gaps);
    controller.lineage.get_or_insert_default().parents = parents;
    Ok(())
}

async fn parents(
    client: &Client,
    resources: &[ApiResource],
    app: &DeliveryObjectRef,
    metadata: &ObjectMeta,
) -> Result<(Vec<DeliveryParent>, Vec<DeliveryGap>), AppError> {
    let mut parents: Vec<DeliveryParent> = Vec::new();
    let mut gaps = Vec::new();
    let mut queue = VecDeque::from([Node {
        object: app.clone(),
        metadata: metadata.clone(),
        trail: vec![app.clone()],
    }]);
    let mut followed = vec![app.clone()];
    while let Some(node) = queue.pop_front() {
        // A Flux claim stays in `managed_by`. Its adapter reads that controller.
        let claims: Vec<_> = claims(&node.object, &node.metadata)
            .into_iter()
            .filter(|claim| claim.provider == DeliveryProvider::Argo)
            .collect();
        for claim in claims {
            if node.trail.len() > MAX_DEPTH || parents.len() >= MAX_PARENTS {
                gaps.push(DeliveryGap {
                    reason: DeliveryGapReason::Truncated,
                    message: format!(
                        "{} has more parents than were read, so its top-level parent is unverified.",
                        name(&node.object)
                    ),
                    object: Some(node.object.clone()),
                });
                break;
            }
            let found = if claim.kind == "ApplicationSet" {
                application_set(client, resources, &node, claim).await?
            } else {
                application(client, resources, &node, claim).await?
            };
            gaps.extend(found.gaps);
            let object = found.parent.object.clone();
            // A label and an annotation can name one parent in two forms.
            let known = parents.iter_mut().find(|parent| {
                object.uid.is_some()
                    && same(&parent.object, &object)
                    && same(&parent.child, &node.object)
            });
            if let Some(known) = known {
                for evidence in found.parent.evidence {
                    if !known.evidence.contains(&evidence) {
                        known.evidence.push(evidence);
                    }
                }
            } else {
                parents.push(found.parent);
            }
            let Some(metadata) = found.metadata else {
                continue;
            };
            if node.trail.iter().any(|below| same(below, &object)) {
                // An Application that manages itself is common and has nothing above it.
                if !same(&node.object, &object) {
                    gaps.push(DeliveryGap {
                        reason: DeliveryGapReason::NotReported,
                        message: format!(
                            "The parents of {} lead back to {}, so there is no top-level parent.",
                            name(&node.object),
                            name(&object)
                        ),
                        object: Some(object),
                    });
                }
            } else if !followed.iter().any(|seen| same(seen, &object)) {
                followed.push(object.clone());
                let mut trail = node.trail.clone();
                trail.push(object.clone());
                queue.push_back(Node {
                    object,
                    metadata,
                    trail,
                });
            }
        }
    }
    Ok((parents, gaps))
}

fn same(left: &DeliveryObjectRef, right: &DeliveryObjectRef) -> bool {
    left.kind == right.kind && left.namespace == right.namespace && left.name == right.name
}

fn name(object: &DeliveryObjectRef) -> String {
    format!("{} {}", object.kind, object.name)
}

fn unknown(message: String) -> DeliveryOverwrite {
    DeliveryOverwrite {
        effect: DeliveryOverwriteEffect::Unknown,
        message,
        exceptions: Vec::new(),
        evidence: Vec::new(),
    }
}

/// A parent that was not established, so nothing is known about what it does to the child.
fn unread(
    relation: DeliveryParentRelation,
    object: DeliveryObjectRef,
    node: &Node,
    claim: DeliveryClaim,
    gap: DeliveryGap,
) -> Found {
    let message = format!(
        "Whether {} resets a direct edit to {} is unknown.",
        name(&object),
        name(&node.object)
    );
    Found {
        parent: DeliveryParent {
            relation,
            object,
            child: node.object.clone(),
            confirmation: DeliveryClaimConfirmation::Unknown,
            evidence: vec![claim.evidence],
            overwrite: unknown(message),
            generators: Vec::new(),
        },
        metadata: None,
        gaps: vec![gap],
    }
}

async fn application_set(
    client: &Client,
    resources: &[ApiResource],
    node: &Node,
    claim: DeliveryClaim,
) -> Result<Found, AppError> {
    let relation = DeliveryParentRelation::GeneratedBy;
    let owner = application_set_owner(&node.metadata).map(|(_, owner)| owner);
    let referenced = DeliveryObjectRef {
        cluster: node.object.cluster.clone(),
        api_version: owner.map(|owner| owner.api_version.clone()),
        kind: claim.kind.clone(),
        namespace: claim.namespace.clone(),
        name: claim.name.clone(),
        uid: owner.map(|owner| owner.uid.clone()),
    };
    let read = match find_discovered_api_resource(resources, GROUP, "ApplicationSet") {
        Some(resource) => {
            get_crd_object(
                client.clone(),
                &resource,
                &referenced.name,
                referenced.namespace.as_deref(),
            )
            .await
        }
        None => Err(AppError::new(
            "ApplicationSet CRD not found",
            AppErrorKind::NotFound,
        )),
    };
    let set = match read {
        Ok(set) => set,
        Err(error) => {
            let gap = read_gap(error, referenced.clone())?;
            return Ok(unread(relation, referenced, node, claim, gap));
        }
    };
    if set.metadata.uid.is_none() || set.metadata.uid != referenced.uid {
        let gap = DeliveryGap {
            reason: DeliveryGapReason::Missing,
            message: format!(
                "The {} that generated {} no longer exists. Another one now has its name.",
                name(&referenced),
                name(&node.object)
            ),
            object: Some(referenced.clone()),
        };
        return Ok(unread(relation, referenced, node, claim, gap));
    }
    let object = object_ref(&node.object.cluster, "ApplicationSet", &set);
    let count = items(&set.data, "/spec/generators").len();
    let gaps = (count > 1).then(|| DeliveryGap {
        reason: DeliveryGapReason::NotReported,
        message: format!(
            "{} has {count} generators, and Argo CD does not record which one produced {}.",
            name(&object),
            name(&node.object)
        ),
        object: Some(object.clone()),
    });
    let mut generators = Vec::new();
    declared_generators(
        items(&set.data, "/spec/generators"),
        "spec.generators",
        &object,
        &mut generators,
    );
    Ok(Found {
        parent: DeliveryParent {
            relation,
            child: node.object.clone(),
            confirmation: DeliveryClaimConfirmation::Confirmed,
            evidence: vec![
                claim.evidence,
                evidence(DeliveryBasis::LiveObservation, &object, "metadata.uid"),
            ],
            overwrite: template_overwrite(&set, &object, &node.object),
            generators,
            object,
        },
        metadata: Some(set.metadata),
        gaps: gaps.into_iter().collect(),
    })
}

fn items<'a>(value: &'a Value, pointer: &str) -> &'a [Value] {
    value
        .pointer(pointer)
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

fn strings<'a>(value: &'a Value, pointer: &str) -> impl Iterator<Item = &'a str> {
    items(value, pointer).iter().filter_map(Value::as_str)
}

/// Every generator with the ones a matrix or merge combines, parent first.
fn declared_generators(
    generators: &[Value],
    field: &str,
    set: &DeliveryObjectRef,
    found: &mut Vec<DeliveryGenerator>,
) {
    for (index, generator) in generators.iter().enumerate() {
        // `selector` filters the results of the generator beside it.
        for (kind, value) in generator
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(kind, value)| kind.as_str() != "selector" && value.is_object())
        {
            let field = format!("{field}[{index}].{kind}");
            found.push(DeliveryGenerator {
                kind: kind.clone(),
                evidence: evidence(DeliveryBasis::Declared, set, &field),
            });
            declared_generators(
                items(value, "/generators"),
                &format!("{field}.generators"),
                set,
                found,
            );
        }
    }
}

/// What the `ApplicationSet` controller does with a direct edit: it replaces the spec, labels,
/// annotations and finalizers by what the template renders, unless `applicationsSync` leaves out
/// updates. `preserveResourcesOnDeletion` only decides about a finalizer.
fn template_overwrite(
    set: &DynamicObject,
    object: &DeliveryObjectRef,
    child: &DeliveryObjectRef,
) -> DeliveryOverwrite {
    let (parent, edited) = (name(object), name(child));
    let declared = |field: &str| evidence(DeliveryBasis::Declared, object, field);
    if set.metadata.deletion_timestamp.is_some() {
        return DeliveryOverwrite {
            evidence: vec![evidence(
                DeliveryBasis::LiveObservation,
                object,
                "metadata.deletionTimestamp",
            )],
            ..unknown(format!(
                "{parent} is being deleted, so it no longer updates {edited}."
            ))
        };
    }
    let policy = text(&set.data, "/spec/syncPolicy/applicationsSync");
    let policy_field = "spec.syncPolicy.applicationsSync";
    let controller = "A policy set on the ApplicationSet controller itself is not read here and can take precedence.";
    if let Some(policy @ ("create-only" | "create-delete")) = policy {
        return DeliveryOverwrite {
            effect: DeliveryOverwriteEffect::Keeps,
            message: format!(
                "{parent} does not update existing Applications ({policy}), so it leaves a direct edit to {edited} in place. {controller}"
            ),
            exceptions: Vec::new(),
            evidence: vec![declared(policy_field)],
        };
    }
    let mut evidence = vec![declared("spec.template")];
    if policy.is_some() {
        evidence.push(declared(policy_field));
    }
    let mut exceptions = Vec::new();
    for (index, rule) in items(&set.data, "/spec/ignoreApplicationDifferences")
        .iter()
        .enumerate()
        .filter(|(_, rule)| text(rule, "/name").is_none_or(|name| name == child.name))
    {
        let before = exceptions.len();
        exceptions.extend(ignored_fields(rule));
        if exceptions.len() > before {
            evidence.push(declared(&format!(
                "spec.ignoreApplicationDifferences[{index}]"
            )));
        }
    }
    let in_sources = exceptions
        .iter()
        .any(|field| field.contains("spec/sources") || field.contains("spec.sources"));
    for kind in ["annotations", "labels"] {
        let before = exceptions.len();
        exceptions.extend(
            strings(&set.data, &format!("/spec/preservedFields/{kind}"))
                .map(|key| format!("metadata.{kind}[\"{key}\"]")),
        );
        if exceptions.len() > before {
            evidence.push(declared(&format!("spec.preservedFields.{kind}")));
        }
    }
    let mut message = format!("{parent} resets a direct edit to {edited} to its template");
    message.push_str(if exceptions.is_empty() {
        "."
    } else {
        ", except in the fields it ignores or preserves."
    });
    if in_sources {
        // The update is a merge patch, which replaces a list as a whole.
        message.push_str(
            " An ignored field in sources is also reset when anything else in that list differs.",
        );
    }
    if set
        .data
        .pointer("/spec/syncPolicy/preserveResourcesOnDeletion")
        == Some(&Value::Bool(true))
    {
        evidence.push(declared("spec.syncPolicy.preserveResourcesOnDeletion"));
        message.push_str(" Its preserveResourcesOnDeletion setting is about deletion, not edits.");
    }
    DeliveryOverwrite {
        effect: DeliveryOverwriteEffect::Resets,
        message: format!("{message} {controller}"),
        exceptions,
        evidence,
    }
}

/// The fields one ignore rule names. An expression can hold a repository URL.
fn ignored_fields(rule: &Value) -> impl Iterator<Item = String> {
    strings(rule, "/jsonPointers")
        .chain(strings(rule, "/jqPathExpressions"))
        .map(without_credentials)
}

async fn application(
    client: &Client,
    resources: &[ApiResource],
    node: &Node,
    claim: DeliveryClaim,
) -> Result<Found, AppError> {
    let relation = DeliveryParentRelation::ManagedBy;
    let query = ControllerQuery {
        client,
        cluster: &node.object.cluster,
        kind: &claim.kind,
        name: &claim.name,
        namespace: claim.namespace.as_deref(),
        uid: None,
        managed: Some(&node.object),
    };
    let app = match find_application(&query, resources, requested(&query)).await? {
        Ok(app) => app,
        Err(gap) => return Ok(unread(relation, requested(&query), node, claim, gap)),
    };
    let report = Report::new(&node.object.cluster, &app);
    let confirmation = report.confirms(&node.object);
    let mut evidence = vec![claim.evidence];
    let overwrite = match (confirmation, report.managed_object(&node.object)) {
        (DeliveryClaimConfirmation::Confirmed, Some((index, entry))) => {
            let field = format!("status.resources[{index}]");
            let entry_evidence = report.fact(DeliveryBasis::ControllerReport, &field, None);
            evidence.push(entry_evidence.clone());
            if entry.get("requiresPruning") == Some(&Value::Bool(true)) {
                DeliveryOverwrite {
                    evidence: vec![entry_evidence],
                    ..unknown(format!(
                        "{} no longer defines {}, so a sync that prunes deletes it.",
                        name(&report.object),
                        name(&node.object)
                    ))
                }
            } else {
                sync_overwrite(&app, &report, &node.object)
            }
        }
        (DeliveryClaimConfirmation::NotReported, _) => unknown(format!(
            "{} does not report {} among its resources.",
            name(&report.object),
            name(&node.object)
        )),
        _ if report.destination().state != DeliveryDestinationState::SameCluster => {
            unknown(format!(
                "{} deploys to another cluster, so it is not confirmed as the parent of {} here.",
                name(&report.object),
                name(&node.object)
            ))
        }
        _ => unknown(format!(
            "{} has no finished comparison of its current spec that shows whether it manages {}.",
            name(&report.object),
            name(&node.object)
        )),
    };
    Ok(Found {
        parent: DeliveryParent {
            relation,
            object: report.object.clone(),
            child: node.object.clone(),
            confirmation,
            evidence,
            overwrite,
            generators: Vec::new(),
        },
        metadata: (confirmation == DeliveryClaimConfirmation::Confirmed)
            .then(|| app.metadata.clone()),
        gaps: Vec::new(),
    })
}

/// What a parent Application does with a direct edit to a child it defines. Only self-heal syncs a
/// revision again that was already synced.
fn sync_overwrite(
    app: &DynamicObject,
    report: &Report<'_>,
    child: &DeliveryObjectRef,
) -> DeliveryOverwrite {
    let (parent, edited) = (name(&report.object), name(child));
    let declared = |field: &str| report.fact(DeliveryBasis::Declared, field, None);
    let skip = "argocd.argoproj.io/skip-reconcile";
    let annotated = |key: &str| {
        app.metadata
            .annotations
            .as_ref()
            .and_then(|annotations| annotations.get(key))
            // `strconv.ParseBool`.
            .is_some_and(|value| {
                matches!(value.as_str(), "1" | "t" | "T" | "true" | "TRUE" | "True")
            })
    };
    if report.deleting() {
        return DeliveryOverwrite {
            evidence: vec![declared("metadata.deletionTimestamp")],
            ..unknown(format!(
                "{parent} is being deleted, so it no longer syncs {edited}."
            ))
        };
    }
    if annotated(skip) {
        return DeliveryOverwrite {
            effect: DeliveryOverwriteEffect::Keeps,
            message: format!(
                "{parent} skips reconciliation, so it leaves a direct edit to {edited} in place until that is turned off."
            ),
            exceptions: Vec::new(),
            evidence: vec![declared(&format!("metadata.annotations[\"{skip}\"]"))],
        };
    }
    let option = |wanted: &str| {
        strings(report.data(), "/spec/syncPolicy/syncOptions").any(|option| option == wanted)
    };
    let respected = option("RespectIgnoreDifferences=true");
    let (exceptions, rules) = ignored_differences(report, child);
    // An ignored edit leaves the child Synced, and a selective sync skips what is Synced.
    let skipped = !respected && !exceptions.is_empty() && option("ApplyOutOfSyncOnly=true");
    let selective = skipped.then(|| declared("spec.syncPolicy.syncOptions"));
    let policy = report.data().pointer("/spec/syncPolicy/automated");
    let automated = policy
        .filter(|policy| policy.is_object() && policy.get("enabled") != Some(&Value::Bool(false)));
    let heals = automated.is_some_and(|policy| policy.get("selfHeal") == Some(&Value::Bool(true)));
    if !heals {
        let trigger = if automated.is_some() {
            "Automated sync is on without self-heal, so a new revision or a manual sync triggers it."
        } else {
            "Automated sync is off, so a person has to start it."
        };
        // Without the option a sync applies the ignored fields as well.
        let (exceptions, rules) = if respected {
            (exceptions, rules)
        } else {
            (Vec::new(), Vec::new())
        };
        return DeliveryOverwrite {
            effect: DeliveryOverwriteEffect::ResetsOnSync,
            message: format!(
                "The next sync of {parent} resets the fields of {edited} that its source sets{}.{} {trigger}",
                if exceptions.is_empty() {
                    ""
                } else {
                    ", except the ones it ignores"
                },
                if skipped {
                    " An edit to only a field it ignores is not reset while ApplyOutOfSyncOnly skips a resource that is in sync."
                } else {
                    ""
                }
            ),
            exceptions,
            evidence: std::iter::once(declared("spec.syncPolicy.automated"))
                .chain(rules)
                .chain(selective)
                .collect(),
        };
    }
    let mut message = format!(
        "{parent} self-heals, so it resets a direct edit to a field of {edited} that its source sets"
    );
    if exceptions.is_empty() {
        message.push('.');
    } else if respected {
        message.push_str(", except in the fields it ignores.");
    } else if skipped {
        message.push_str(
            ". An edit to only a field it ignores starts no self-heal, and is not reset while ApplyOutOfSyncOnly skips a resource that is in sync.",
        );
    } else {
        message.push_str(
            ". An edit to a field it ignores starts no self-heal, but the next sync resets it.",
        );
    }
    DeliveryOverwrite {
        effect: DeliveryOverwriteEffect::Resets,
        message,
        exceptions,
        evidence: std::iter::once(declared("spec.syncPolicy.automated.selfHeal"))
            .chain(rules)
            .chain(selective)
            .collect(),
    }
}

/// Fields of `child` in the parent's own `ignoreDifferences`. Argo CD's system-wide rules are in a
/// `ConfigMap` that is not read.
fn ignored_differences(
    report: &Report<'_>,
    child: &DeliveryObjectRef,
) -> (Vec<String>, Vec<DeliveryEvidence>) {
    let mut fields = Vec::new();
    let mut rules = Vec::new();
    for (index, rule) in items(report.data(), "/spec/ignoreDifferences")
        .iter()
        .enumerate()
        .filter(|(_, rule)| {
            let is = |pointer: &str, value: Option<&str>| {
                text(rule, pointer).is_none_or(|wanted| Some(wanted) == value)
            };
            glob::matches(text(rule, "/group").unwrap_or(""), GROUP)
                && glob::matches(text(rule, "/kind").unwrap_or(""), &child.kind)
                && is("/name", Some(&child.name))
                && is("/namespace", child.namespace.as_deref())
        })
    {
        let before = fields.len();
        fields.extend(ignored_fields(rule));
        fields.extend(
            strings(rule, "/managedFieldsManagers")
                .map(|manager| format!("fields managed by {manager}")),
        );
        if fields.len() > before {
            rules.push(report.fact(
                DeliveryBasis::Declared,
                &format!("spec.ignoreDifferences[{index}]"),
                None,
            ));
        }
    }
    (fields, rules)
}
