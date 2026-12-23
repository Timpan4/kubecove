//! `HTTPRoute` and `GRPCRoute`: parents with their status, rules and backends.

use super::GATEWAY_GROUP;
use super::backends::Backends;
use super::lookup::{Lookup, ObjectRead};
use super::spec::{
    ObjectKey, ParentRef, ParentStatus, RouteFilter, RouteMatch, RouteRule, RouteSpec, RouteStatus,
    match_text, mirrors,
};
use super::status::{conditions, positive, row, state_text, verdict, with_resolved_refs};
use crate::commands::MAX_LIST_CONCURRENCY;
use crate::models::{
    AppError, GatewayCondition, GatewayInspection, GatewayObjectState, GatewayRouteDetail,
    GatewayRouteParent, GatewayRouteRule, GatewayTone, GatewayVerdict,
};
use kube::api::DynamicObject;
use kubecove_kube::commands::list_projection::bounded_join_all;
use std::collections::{BTreeMap, BTreeSet};

pub(super) async fn inspect(
    lookup: &Lookup,
    object: &DynamicObject,
    route: &GatewayInspection,
) -> Result<GatewayRouteDetail, AppError> {
    let namespace = route.namespace.as_str();
    let spec: RouteSpec = super::decoded(&object.data, "spec")?;
    let status: RouteStatus = super::decoded(&object.data, "status")?;

    let parent_keys: BTreeSet<_> = spec
        .parent_refs
        .iter()
        .map(|parent| parent.key(namespace))
        .collect();
    // Collected before the reads: a borrowing iterator held across an await
    // would keep this future from being `Send` for every lifetime.
    let backend_keys: BTreeSet<_> = spec
        .rules
        .iter()
        .flat_map(RouteRule::references)
        .map(|reference| reference.key(namespace))
        .collect();
    let (parents, backends) = futures_util::future::join(
        bounded_join_all(
            parent_keys.into_iter().map(|key| async move {
                let read = lookup.object(&key).await;
                (key, read)
            }),
            MAX_LIST_CONCURRENCY,
        ),
        Backends::read(lookup, &route.kind, namespace, backend_keys),
    )
    .await;
    let parents: BTreeMap<_, _> = parents.into_iter().collect();

    Ok(GatewayRouteDetail {
        hostnames: spec.hostnames,
        parents: route_parents(
            lookup,
            &spec.parent_refs,
            &status.parents,
            &parents,
            namespace,
            route.generation,
        ),
        rules: spec
            .rules
            .iter()
            .map(|rule| route_rule(rule, &backends, route.kind == "HTTPRoute"))
            .collect(),
    })
}

/// The conditions every controller reported for `parent`.
pub(super) fn parent_conditions(
    parent: &ParentRef,
    statuses: &[ParentStatus],
    namespace: &str,
    generation: Option<i64>,
) -> Vec<GatewayCondition> {
    statuses
        .iter()
        .filter(|status| status.parent_ref.same_parent(parent, namespace))
        .flat_map(|status| {
            conditions(
                &status.conditions,
                status.controller_name.as_deref(),
                generation,
            )
        })
        .collect()
}

pub(super) fn acceptance(conditions: &[GatewayCondition]) -> GatewayVerdict {
    with_resolved_refs(positive(conditions, "Accepted", "Accepted"), conditions)
}

fn route_parents(
    lookup: &Lookup,
    configured: &[ParentRef],
    statuses: &[ParentStatus],
    reads: &BTreeMap<ObjectKey, ObjectRead>,
    namespace: &str,
    generation: Option<i64>,
) -> Vec<GatewayRouteParent> {
    let mut removed: Vec<&ParentRef> = Vec::new();
    for status in statuses {
        let reference = &status.parent_ref;
        let known = |parent: &ParentRef| parent.same_parent(reference, namespace);
        if !configured.iter().any(known) && !removed.iter().any(|parent| known(parent)) {
            removed.push(reference);
        }
    }
    configured
        .iter()
        .map(|parent| (parent, true))
        .chain(removed.into_iter().map(|parent| (parent, false)))
        .map(|(parent, configured)| {
            let key = parent.key(namespace);
            let unread = lookup.unread(&key);
            let read = reads.get(&key).unwrap_or(&unread);
            let conditions = parent_conditions(parent, statuses, namespace, generation);
            let controllers: BTreeSet<_> = statuses
                .iter()
                .filter(|status| status.parent_ref.same_parent(parent, namespace))
                .filter_map(|status| status.controller_name.as_deref())
                .collect();
            let mut rows = vec![row(
                &key.kind,
                if configured {
                    state_text(read.state, read.message.as_deref())
                } else {
                    "Not in the route spec. A controller still reports status for it".into()
                },
            )];
            if let Some(section) = &parent.section_name {
                rows.push(row(section_label(&key), section.as_str()));
            }
            if let Some(port) = parent.port {
                rows.push(row("Port", port.to_string()));
            }
            rows.push(row(
                "Controller",
                if controllers.is_empty() {
                    "None reported".to_owned()
                } else {
                    controllers.into_iter().collect::<Vec<_>>().join(", ")
                },
            ));
            let verdict = if !configured {
                verdict(GatewayTone::Warning, "Leftover status")
            } else if read.state == GatewayObjectState::Missing {
                verdict(GatewayTone::Error, format!("{} not found", key.kind))
            } else {
                acceptance(&conditions)
            };
            GatewayRouteParent {
                configured,
                object: read.describe(&key),
                section_name: parent.section_name.clone(),
                port: parent.port,
                conditions,
                verdict,
                rows,
                next: read.next.clone(),
            }
        })
        .collect()
}

/// What `sectionName` selects depends on the kind of parent.
fn section_label(parent: &ObjectKey) -> &'static str {
    match (parent.group.as_str(), parent.kind.as_str()) {
        (GATEWAY_GROUP, _) => "Listener",
        ("", "Service") => "Port name",
        _ => "Section",
    }
}

fn filter_types(filters: &[RouteFilter]) -> Vec<String> {
    filters
        .iter()
        .map(|filter| filter.filter_type.clone())
        .collect()
}

fn route_rule(rule: &RouteRule, backends: &Backends, http: bool) -> GatewayRouteRule {
    let mut matches: Vec<_> = rule
        .matches
        .iter()
        .map(|item| match_text(item, http))
        .collect();
    if matches.is_empty() {
        matches.push(match_text(&RouteMatch::default(), http));
    }
    let mut resolved = Vec::new();
    for backend in &rule.backend_refs {
        let mut card = backends.resolve(&backend.reference, false);
        if !backend.filters.is_empty() {
            card.rows
                .push(row("Filters", filter_types(&backend.filters).join(", ")));
        }
        // A mirror on one backend copies only the requests sent to that backend.
        let source = format!(
            "Requests to {} {}{}{}",
            card.object.kind,
            card.object
                .namespace
                .as_ref()
                .map_or(String::new(), |namespace| format!("{namespace}/")),
            card.object.name,
            card.port.map_or(String::new(), |port| format!(":{port}"))
        );
        resolved.push(card);
        resolved.extend(mirrors(&backend.filters).map(|mirror| {
            let mut card = backends.resolve(mirror, true);
            card.rows.push(row("Mirrors", source.as_str()));
            card
        }));
    }
    resolved.extend(mirrors(&rule.filters).map(|mirror| backends.resolve(mirror, true)));
    GatewayRouteRule {
        name: rule.name.clone(),
        matches,
        filters: filter_types(&rule.filters),
        backends: resolved,
    }
}
