//! The evidence as titled sections of cards, worded as `inspectionSections` in
//! `src/lib/gateway-inspection.ts`.

use kubecove_lib::models::{
    GatewayCondition, GatewayDetail, GatewayFreshness, GatewayInspection, GatewayObject,
    GatewayObjectState, GatewayRouteDetail, GatewayTarget, GatewayVerdict, ResourceDetailRow,
};

const CONFIGURED: &str = "Configured in the spec";
const REPORTED: &str = "Reported by the controller";

pub(super) struct Card {
    pub title: String,
    pub verdict: GatewayVerdict,
    pub rows: Vec<ResourceDetailRow>,
    pub conditions: Vec<GatewayCondition>,
    pub next: Vec<GatewayTarget>,
    /// Objects of the same kind as a missing object, offered in its place.
    pub similar: Vec<GatewayTarget>,
}

pub(super) struct Section {
    pub title: String,
    /// Where the facts in the section come from.
    pub source: &'static str,
    pub cards: Vec<Card>,
    pub notes: Vec<String>,
}

fn object_name(kind: &str, namespace: Option<&str>, name: &str) -> String {
    match namespace {
        Some(namespace) => format!("{kind} {namespace}/{name}"),
        None => format!("{kind} {name}"),
    }
}

fn name_of(object: &GatewayObject) -> String {
    object_name(&object.kind, object.namespace.as_deref(), &object.name)
}

pub(super) fn target_name(target: &GatewayTarget) -> String {
    object_name(
        &target.resource_kind.kind,
        target.namespace.as_deref(),
        &target.name,
    )
}

fn listener_suffix(section: Option<&str>, port: Option<i64>) -> String {
    let section = section.map_or(String::new(), |section| format!(" · {section}"));
    let port = port.map_or(String::new(), |port| format!(" · port {port}"));
    section + &port
}

/// Splits what to open next into similar objects of a missing one, and the rest.
fn open_targets(
    object: &GatewayObject,
    targets: &[GatewayTarget],
) -> (Vec<GatewayTarget>, Vec<GatewayTarget>) {
    targets.iter().cloned().partition(|target| {
        object.state == GatewayObjectState::Missing && target.resource_kind.kind == object.kind
    })
}

fn note_if(empty: bool, note: &str) -> Vec<String> {
    if empty { vec![note.to_owned()] } else { vec![] }
}

fn joined(values: &[String], empty: &str) -> String {
    if values.is_empty() {
        empty.to_owned()
    } else {
        values.join(", ")
    }
}

fn row(label: &str, value: String) -> ResourceDetailRow {
    ResourceDetailRow {
        label: label.to_owned(),
        value,
    }
}

fn route(detail: &GatewayRouteDetail) -> Vec<Section> {
    let parents = detail.parents.iter().map(|parent| {
        let (similar, next) = open_targets(&parent.object, &parent.next);
        Card {
            title: name_of(&parent.object)
                + &listener_suffix(parent.section_name.as_deref(), parent.port),
            verdict: parent.verdict.clone(),
            rows: parent.rows.clone(),
            conditions: parent.conditions.clone(),
            next,
            similar,
        }
    });
    let mut sections = vec![
        Section {
            title: "Hostnames".into(),
            source: CONFIGURED,
            cards: vec![],
            notes: if detail.hostnames.is_empty() {
                vec!["Any hostname the listener accepts".into()]
            } else {
                detail.hostnames.clone()
            },
        },
        Section {
            title: "Parents".into(),
            source: "Spec references, live lookups and controller conditions",
            cards: parents.collect(),
            notes: note_if(detail.parents.is_empty(), "No parents configured"),
        },
    ];
    sections.extend(detail.rules.iter().enumerate().map(|(index, rule)| {
        let backends = rule.backends.iter().map(|backend| {
            let (similar, next) = open_targets(&backend.object, &backend.next);
            Card {
                title: format!(
                    "{}{}{}",
                    if backend.mirror { "Mirror to " } else { "" },
                    name_of(&backend.object),
                    backend
                        .port
                        .map_or(String::new(), |port| format!(":{port}"))
                ),
                verdict: backend.verdict.clone(),
                rows: backend.rows.clone(),
                conditions: vec![],
                next,
                similar,
            }
        });
        let mut notes = rule.matches.clone();
        notes.extend(rule.filters.iter().map(|filter| format!("Filter {filter}")));
        notes.extend(note_if(rule.backends.is_empty(), "No backends configured"));
        Section {
            title: match &rule.name {
                Some(name) => format!("Rule {} · {name}", index + 1),
                None => format!("Rule {}", index + 1),
            },
            source: "Matches from the spec, backends read from the cluster",
            cards: backends.collect(),
            notes,
        }
    }));
    sections
}

fn gateway(detail: &GatewayDetail) -> Vec<Section> {
    let class = &detail.class;
    let (class_similar, class_next) = open_targets(&class.object, &class.next);
    let listeners = detail.listeners.iter().map(|listener| Card {
        title: format!("Listener {}", listener.name),
        verdict: listener.verdict.clone(),
        rows: listener.rows.clone(),
        conditions: listener.conditions.clone(),
        next: listener.next.clone(),
        similar: vec![],
    });
    let routes = detail.routes.iter().map(|route| Card {
        title: target_name(&route.target)
            + &listener_suffix(route.section_name.as_deref(), route.port),
        verdict: route.verdict.clone(),
        rows: vec![],
        conditions: route.conditions.clone(),
        next: vec![route.target.clone()],
        similar: vec![],
    });
    // An incomplete list never reads as "no routes".
    let mut route_notes: Vec<_> = detail
        .route_gaps
        .iter()
        .map(|gap| format!("Incomplete. {gap}"))
        .collect();
    route_notes.extend(note_if(
        detail.routes.is_empty(),
        if detail.route_gaps.is_empty() {
            "No routes name this Gateway"
        } else {
            "None found in the lists that were read"
        },
    ));
    vec![
        Section {
            title: "Gateway status".into(),
            source: REPORTED,
            cards: vec![
                Card {
                    title: "Gateway".into(),
                    verdict: detail.verdict.clone(),
                    rows: vec![
                        row(
                            "Requested",
                            joined(&detail.requested_addresses, "No address requested"),
                        ),
                        row(
                            "Assigned",
                            joined(&detail.assigned_addresses, "No address reported"),
                        ),
                    ],
                    conditions: detail.conditions.clone(),
                    next: vec![],
                    similar: vec![],
                },
                Card {
                    title: name_of(&class.object),
                    verdict: class.verdict.clone(),
                    rows: vec![row(
                        "Controller",
                        class.controller_name.clone().unwrap_or("Unknown".into()),
                    )],
                    conditions: class.conditions.clone(),
                    next: class_next,
                    similar: class_similar,
                },
            ],
            notes: vec![],
        },
        Section {
            title: "Listeners".into(),
            source: "Settings from the spec, conditions from the controller",
            cards: listeners.collect(),
            notes: note_if(detail.listeners.is_empty(), "No listeners configured"),
        },
        Section {
            title: "Routes".into(),
            source: "Routes whose spec names this Gateway",
            cards: routes.collect(),
            notes: route_notes,
        },
    ]
}

pub(super) fn build(inspection: &GatewayInspection) -> Vec<Section> {
    match (&inspection.route, &inspection.gateway) {
        (Some(detail), _) => route(detail),
        (None, Some(detail)) => gateway(detail),
        (None, None) => vec![],
    }
}

pub(super) fn condition_title(condition: &GatewayCondition) -> String {
    let reason = condition
        .reason
        .as_deref()
        .filter(|reason| !reason.is_empty())
        .map_or(String::new(), |reason| format!(" · {reason}"));
    format!("{}: {}{reason}", condition.condition_type, condition.status)
}

pub(super) fn condition_detail(condition: &GatewayCondition) -> String {
    let observed = match (
        condition.freshness,
        condition.observed_generation,
        condition.generation,
    ) {
        (GatewayFreshness::Unknown, ..) | (_, None, _) | (_, _, None) => {
            "Observed generation not reported".to_owned()
        }
        (freshness, Some(observed), Some(generation)) => {
            let stale = if freshness == GatewayFreshness::Stale {
                " · Stale"
            } else {
                ""
            };
            format!("Generation {observed} of {generation}{stale}")
        }
    };
    match &condition.controller {
        Some(controller) => format!("{observed} · {controller}"),
        None => observed,
    }
}
