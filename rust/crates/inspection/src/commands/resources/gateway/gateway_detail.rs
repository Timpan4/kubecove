//! `Gateway`: class, listeners, addresses and the routes that name it.

use super::GATEWAY_GROUP;
use super::lookup::{Lookup, ObjectRead, builtin, failure_state, target};
use super::route::{acceptance, parent_conditions};
use super::spec::{
    Address, GatewaySpec, GatewayStatus, ListenerSpec, ListenerStatus, ObjectKey, RouteSpec,
    RouteStatus,
};
use super::status::{
    Report, conditions, positive, report, row, stale_suffix, verdict, with_resolved_refs,
};
use crate::commands::MAX_LIST_CONCURRENCY;
use crate::models::{
    AppError, DiscoveredResourceKind, GatewayAttachedRoute, GatewayClassDetail, GatewayCondition,
    GatewayDetail, GatewayListener, GatewayObject, GatewayObjectState, GatewayTarget, GatewayTone,
    GatewayVerdict,
};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::Condition;
use kube::api::DynamicObject;
use kubecove_kube::commands::list_projection::bounded_join_all;
use serde_json::Value;

const ROUTE_LIMIT: usize = 200;

pub(super) async fn inspect(
    lookup: &Lookup,
    object: &DynamicObject,
    namespace: &str,
) -> Result<GatewayDetail, AppError> {
    let spec: GatewaySpec = super::decoded(&object.data, "spec")?;
    let status: GatewayStatus = super::decoded(&object.data, "status")?;
    let generation = object.metadata.generation;
    let gateway = ObjectKey {
        group: GATEWAY_GROUP.into(),
        kind: "Gateway".into(),
        namespace: namespace.to_owned(),
        name: object.metadata.name.clone().unwrap_or_default(),
    };
    // GatewayClass is cluster-scoped, so the namespace is only a placeholder.
    let class_key = ObjectKey {
        group: GATEWAY_GROUP.into(),
        kind: "GatewayClass".into(),
        namespace: namespace.to_owned(),
        name: spec.gateway_class_name.clone(),
    };
    let route_reads: Vec<_> = lookup
        .route_kinds()
        .map(|kind| attached_routes(lookup, kind, &gateway))
        .collect();
    let (class, routes) = futures_util::future::join(
        lookup.object(&class_key),
        bounded_join_all(route_reads, MAX_LIST_CONCURRENCY),
    )
    .await;

    let reported = conditions(&status.conditions, None, generation);
    let class = class_detail(&class_key, &class)?;
    let (mut attached, mut route_gaps) = (Vec::new(), Vec::new());
    for (rows, gaps) in routes {
        attached.extend(rows);
        route_gaps.extend(gaps);
    }
    if let Some(message) = &lookup.undiscovered {
        route_gaps.push(format!("Some route kinds may be missing: {message}"));
    }
    if attached.len() > ROUTE_LIMIT {
        route_gaps.push(format!(
            "Showing {ROUTE_LIMIT} of {} references to this Gateway",
            attached.len()
        ));
        attached.truncate(ROUTE_LIMIT);
    }

    Ok(GatewayDetail {
        listeners: listeners(
            &spec.listeners,
            &status.listeners,
            &class,
            namespace,
            generation,
        ),
        class,
        verdict: programmed(&reported),
        conditions: reported,
        requested_addresses: addresses(&spec.addresses),
        assigned_addresses: addresses(&status.addresses),
        routes: attached,
        route_gaps,
    })
}

/// `Programmed`, unless the controller rejected the object first.
fn programmed(conditions: &[GatewayCondition]) -> GatewayVerdict {
    if matches!(report(conditions, "Accepted"), Report::False(_)) {
        return positive(conditions, "Accepted", "Accepted");
    }
    positive(conditions, "Programmed", "Programmed")
}

fn class_detail(key: &ObjectKey, read: &ObjectRead) -> Result<GatewayClassDetail, AppError> {
    let mut controller_name = None;
    let mut reported = Vec::new();
    if let Some(class) = &read.object {
        controller_name = class
            .data
            .pointer("/spec/controllerName")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let status = class.data.get("status").unwrap_or(&Value::Null);
        let raw: Vec<Condition> = super::decoded(status, "conditions")?;
        reported = conditions(&raw, None, class.metadata.generation);
    }
    let verdict = match read.state {
        GatewayObjectState::Found => positive(&reported, "Accepted", "Accepted"),
        GatewayObjectState::Missing => verdict(GatewayTone::Error, "GatewayClass not found"),
        GatewayObjectState::Denied => verdict(
            GatewayTone::Warning,
            "GatewayClass unknown: permission denied",
        ),
        _ => verdict(GatewayTone::Warning, "GatewayClass unknown"),
    };
    Ok(GatewayClassDetail {
        // Also without a namespace when discovery of the kind failed.
        object: GatewayObject {
            namespace: None,
            ..read.describe(key)
        },
        controller_name,
        conditions: reported,
        verdict,
        next: read.next.clone(),
    })
}

fn addresses(items: &[Address]) -> Vec<String> {
    items
        .iter()
        .map(|item| {
            format!(
                "{} {}",
                item.address_type.as_deref().unwrap_or("IPAddress"),
                item.value.as_deref().unwrap_or("(assigned by controller)")
            )
        })
        .collect()
}

fn listeners(
    configured: &[ListenerSpec],
    statuses: &[ListenerStatus],
    class: &GatewayClassDetail,
    namespace: &str,
    generation: Option<i64>,
) -> Vec<GatewayListener> {
    let current = configured.iter().map(|listener| {
        let status = statuses.iter().find(|status| status.name == listener.name);
        let reported =
            status.map_or_default(|status| conditions(&status.conditions, None, generation));
        let verdict = listener_verdict(&reported);
        GatewayListener {
            configured: true,
            name: listener.name.clone(),
            attached_routes: status.and_then(|status| status.attached_routes),
            next: if verdict.tone == GatewayTone::Success {
                Vec::new()
            } else {
                listener_next(listener, &reported, class, namespace)
            },
            rows: listener_rows(listener, status),
            conditions: reported,
            verdict,
        }
    });
    let removed = statuses
        .iter()
        .filter(|status| {
            !configured
                .iter()
                .any(|listener| listener.name == status.name)
        })
        .map(|status| GatewayListener {
            configured: false,
            name: status.name.clone(),
            attached_routes: status.attached_routes,
            conditions: conditions(&status.conditions, None, generation),
            verdict: verdict(GatewayTone::Warning, "Leftover status"),
            rows: vec![row(
                "Listener",
                "Not in the Gateway spec. The controller still reports status for it",
            )],
            next: Vec::new(),
        });
    current.chain(removed).collect()
}

fn listener_verdict(conditions: &[GatewayCondition]) -> GatewayVerdict {
    // `Conflicted` is the one listener condition where True is the problem.
    if let Some(conflict) = conditions
        .iter()
        .find(|condition| condition.condition_type == "Conflicted" && condition.status == "True")
    {
        return verdict(
            GatewayTone::Error,
            format!(
                "Conflicted: {}{}",
                conflict.reason.as_deref().unwrap_or("no reason reported"),
                stale_suffix(conflict.freshness)
            ),
        );
    }
    with_resolved_refs(programmed(conditions), conditions)
}

fn listener_rows(
    listener: &ListenerSpec,
    status: Option<&ListenerStatus>,
) -> Vec<crate::models::ResourceDetailRow> {
    let mut rows = vec![
        row(
            "Port",
            match listener.port {
                Some(port) => format!("{port} · {}", listener.protocol),
                None => listener.protocol.clone(),
            },
        ),
        row(
            "Hostname",
            listener
                .hostname
                .as_deref()
                .filter(|hostname| !hostname.is_empty())
                .unwrap_or("Any"),
        ),
    ];
    if let Some(tls) = &listener.tls {
        rows.push(row("TLS", tls.mode.as_deref().unwrap_or("Terminate")));
    }
    let from = listener
        .allowed_routes
        .pointer("/namespaces/from")
        .and_then(Value::as_str)
        .unwrap_or("Same");
    rows.push(row("Routes from", format!("{from} namespaces")));
    rows.push(row(
        "Attached routes",
        status
            .and_then(|status| status.attached_routes)
            .map_or("Not reported".to_owned(), |count| {
                format!("{count} reported by the controller")
            }),
    ));
    rows
}

/// The certificate when references are unresolved, then the class whose
/// controller owns the status.
fn listener_next(
    listener: &ListenerSpec,
    conditions: &[GatewayCondition],
    class: &GatewayClassDetail,
    namespace: &str,
) -> Vec<GatewayTarget> {
    let mut next = Vec::new();
    if let (Report::False(_), Some(tls), Some(secret)) = (
        report(conditions, "ResolvedRefs"),
        &listener.tls,
        builtin("Secret"),
    ) {
        next.extend(
            tls.certificate_refs
                .iter()
                .filter(|reference| {
                    reference.group.as_deref().unwrap_or_default().is_empty()
                        && reference.kind.as_deref().unwrap_or("Secret") == "Secret"
                })
                .map(|reference| {
                    let certificate = reference
                        .namespace
                        .as_deref()
                        .filter(|namespace| !namespace.is_empty())
                        .unwrap_or(namespace);
                    target(&secret, Some(certificate), &reference.name, None)
                }),
        );
    }
    next.extend(class.next.iter().cloned());
    next
}

/// Routes of `kind` that name `gateway`, and everything the list could not cover.
/// Without a cluster-wide list permission this reads the Gateway's namespace.
async fn attached_routes(
    lookup: &Lookup,
    kind: &DiscoveredResourceKind,
    gateway: &ObjectKey,
) -> (Vec<GatewayAttachedRoute>, Vec<String>) {
    let name = &kind.kind;
    let mut gaps = Vec::new();
    let mut page = lookup.page(kind, None).await;
    if let Err(error) = &page
        && failure_state(error) == GatewayObjectState::Denied
    {
        gaps.push(format!(
            "{name}: listing all namespaces is denied, so only {} was checked",
            gateway.namespace
        ));
        page = lookup.page(kind, Some(&gateway.namespace)).await;
    }
    let (objects, partial) = match page {
        Ok(page) => page,
        Err(error) => {
            if failure_state(&error) == GatewayObjectState::Denied {
                // Denied in the Gateway's namespace too, so this replaces the narrower gap.
                gaps = vec![format!("{name}: permission denied")];
            } else {
                gaps.push(format!("{name}: list failed"));
            }
            return (Vec::new(), gaps);
        }
    };
    if partial {
        gaps.push(format!("{name}: only the first {} read", objects.len()));
    }

    let mut attached = Vec::new();
    let mut unreadable = false;
    for object in &objects {
        let (Ok(spec), Ok(status)) = (
            super::decoded::<RouteSpec>(&parents_only(&object.data), "spec"),
            super::decoded::<RouteStatus>(&object.data, "status"),
        ) else {
            unreadable = true;
            continue;
        };
        let namespace = object.metadata.namespace.as_deref().unwrap_or_default();
        for parent in &spec.parent_refs {
            if parent.key(namespace) != *gateway {
                continue;
            }
            let conditions = parent_conditions(
                parent,
                &status.parents,
                namespace,
                object.metadata.generation,
            );
            attached.push(GatewayAttachedRoute {
                target: target(
                    kind,
                    Some(namespace),
                    object.metadata.name.as_deref().unwrap_or_default(),
                    object.metadata.uid.clone(),
                ),
                section_name: parent.section_name.clone(),
                port: parent.port,
                verdict: acceptance(&conditions),
                conditions,
            });
        }
    }
    if unreadable {
        gaps.push(format!("{name}: some routes could not be read"));
    }
    (attached, gaps)
}

/// Other route kinds shape their rules differently, and only parents matter here.
fn parents_only(data: &Value) -> Value {
    let parents = data.pointer("/spec/parentRefs").cloned();
    serde_json::json!({ "spec": { "parentRefs": parents.unwrap_or_else(|| Value::Array(Vec::new())) } })
}
