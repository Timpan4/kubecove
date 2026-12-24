//! The configured paths of two compared Services or Ingresses, mirroring `PathCompare.svelte`
//! and `path-compare.ts`. It compares configuration and observed endpoint state, not traffic.
//!
//! The comparison owns both reads, so choosing another copy or closing the panel cancels them.

use super::super::Inspector;
use super::super::details_tab::can_follow;
use super::super::request::Fetch;
use crate::targets::TestSupportExt;
use crate::theme::Tokens;
use crate::ui;
use gpui_kit::{Context, Div, SharedString, div, prelude::*, px};
use kubecove_lib::models::{
    AppError, AppErrorKind, PathFindingSeverity, RequestPath, ResourceSummary,
    redact_sensitive_detail,
};

const ROLES: [&str; 2] = ["This copy", "Selected copy"];
const ABSENT: &str = "Not on this path";

pub(super) struct PathComparison {
    sides: [Side; 2],
}

struct Side {
    row: ResourceSummary,
    read: Fetch<RequestPath>,
}

fn failure(error: AppError) -> String {
    match error.kind {
        AppErrorKind::Forbidden => {
            "Access denied. You have no permission to read this copy.".into()
        }
        AppErrorKind::NotFound => "Not found. This copy was deleted or replaced.".into(),
        AppErrorKind::Cancelled => {
            "The read was cancelled. Compare again to read this copy.".into()
        }
        _ => format!(
            "The read failed: {}",
            redact_sensitive_detail(&error.message)
        ),
    }
}

/// Accepts a path only for the copy it was requested for.
fn accept(
    row: &ResourceSummary,
    result: Result<RequestPath, AppError>,
) -> Result<RequestPath, String> {
    let path = result.map_err(failure)?;
    let same = path.cluster_context == row.cluster
        && path.kind == row.kind
        && Some(&path.namespace) == row.namespace.as_ref()
        && path.name == row.name;
    if same && (row.uid.is_none() || path.uid == row.uid) {
        Ok(path)
    } else {
        Err("The reply describes another object, so it is not shown.".into())
    }
}

/// The outcome of a copy, as its own details state it. An Ingress has one for each route.
fn outcome(path: &RequestPath) -> Vec<String> {
    if path.kind == "Ingress" {
        let route = |route: &kubecove_lib::models::RequestRoute| {
            let finding = route.finding.as_ref().map(|finding| &finding.message);
            let said = finding.or(route.clear.as_ref()).unwrap_or(&route.backend);
            format!("{}: {said}", route.label)
        };
        return path.routes.iter().map(route).collect();
    }
    path.services
        .iter()
        .flat_map(|service| {
            let findings = service.findings.iter().map(|finding| &finding.message);
            std::iter::once(&service.summary).chain(findings).cloned()
        })
        .collect()
}

/// Each configured part with what it states. A repeated label keeps its last value.
fn parts(path: &RequestPath) -> Vec<(String, &str)> {
    let mut parts: Vec<(String, &str)> = Vec::new();
    let mut set = |label: String, value| match parts.iter_mut().find(|(known, _)| *known == label) {
        Some(part) => part.1 = value,
        None => parts.push((label, value)),
    };
    for route in &path.routes {
        set(route.label.clone(), route.backend.as_str());
    }
    for service in &path.services {
        let prefix = if path.kind == "Ingress" {
            format!("{}: ", service.service.name)
        } else {
            String::new()
        };
        set(
            format!("{prefix}Service type"),
            service.service_type.as_str(),
        );
        for step in &service.steps {
            set(format!("{prefix}{}", step.label), step.value.as_str());
        }
    }
    parts
}

/// Whether a read behind this path failed, was cut short or was left out.
fn incomplete(path: &RequestPath) -> bool {
    let routes = path
        .routes
        .iter()
        .filter_map(|route| route.finding.as_ref());
    let services = path.services.iter().flat_map(|service| &service.findings);
    path.omitted_routes + path.omitted_services > 0
        || routes
            .chain(services)
            .any(|finding| finding.severity == PathFindingSeverity::Unverified)
}

#[derive(Debug, PartialEq)]
struct Difference {
    label: String,
    values: [String; 2],
}

/// `comparePaths`.
fn compare(left: &RequestPath, right: &RequestPath) -> (String, Vec<Difference>) {
    let (ours, theirs) = (parts(left), parts(right));
    let value = |parts: &[(String, &str)], label: &str| {
        let part = parts.iter().find(|(known, _)| known == label);
        part.map_or(ABSENT, |(_, value)| *value).to_owned()
    };
    let only_theirs = theirs
        .iter()
        .filter(|(label, _)| !ours.iter().any(|(known, _)| known == label));
    let differences: Vec<_> = ours
        .iter()
        .chain(only_theirs)
        .map(|(label, _)| Difference {
            label: label.clone(),
            values: [value(&ours, label), value(&theirs, label)],
        })
        .filter(|difference| difference.values[0] != difference.values[1])
        .collect();
    let mut headline = match differences.len() {
        0 => "No difference found on the configured path.".to_owned(),
        1 => "1 part of the configured path differs.".to_owned(),
        count => format!("{count} parts of the configured path differ."),
    };
    if incomplete(left) || incomplete(right) {
        headline.push_str(" Some parts could not be read, so more can differ.");
    }
    (headline, differences)
}

impl Inspector {
    /// Reads both copies' paths. `None` for a kind that has no configured path.
    pub(super) fn read_path_comparison(
        &self,
        focus: &ResourceSummary,
        candidate: &ResourceSummary,
        cx: &mut Context<Self>,
    ) -> Option<PathComparison> {
        if !can_follow(focus) || !can_follow(candidate) {
            return None;
        }
        Some(PathComparison {
            sides: [
                self.read_path_side(0, focus, cx),
                self.read_path_side(1, candidate, cx),
            ],
        })
    }

    fn read_path_side(&self, index: usize, row: &ResourceSummary, cx: &mut Context<Self>) -> Side {
        let read = self
            .timings
            .measure("get_request_path", self.backend.request_path(row.clone()));
        let expected = row.clone();
        // The comparison owns this task, so a reply never reaches a later comparison.
        let task = cx.spawn(async move |this, cx| {
            let result = accept(&expected, read.await);
            let _ = this.update(cx, |this, cx| {
                let paths = this.comparison_mut().and_then(|state| state.path.as_mut());
                if let Some(paths) = paths {
                    paths.sides[index].read = match result {
                        Ok(path) => Fetch::Ready(path),
                        Err(message) => Fetch::Failed(message),
                    };
                }
                cx.notify();
            });
        });
        Side {
            row: row.clone(),
            read: Fetch::start(task),
        }
    }
}

/// Wrapping text that the drivers read by its label.
fn text(id: String, content: &str) -> impl IntoElement + Styled + use<> {
    ui::xs(content.to_owned())
        .w_full()
        .min_w_0()
        .id(SharedString::from(id))
        .test_support()
        .aria_label(content.to_owned())
}

impl PathComparison {
    pub(super) fn section(&self) -> Div {
        let [left, right] = &self.sides;
        let (headline, differences) = match (&left.read, &right.read) {
            (Fetch::Ready(left), Fetch::Ready(right)) => compare(left, right),
            (left, right) if left.loading() || right.loading() => (String::new(), Vec::new()),
            _ => (
                "The paths were not compared. One or both copies could not be read.".to_owned(),
                Vec::new(),
            ),
        };
        div()
            .flex()
            .flex_col()
            .min_w_0()
            .gap(px(12.))
            .when(!headline.is_empty(), |section| {
                section.child(
                    ui::medium(div()).child(text("compare-path-headline".to_owned(), &headline)),
                )
            })
            .child(
                div().flex().flex_col().gap(px(8.)).children(
                    self.sides
                        .iter()
                        .enumerate()
                        .map(|(index, side)| side_card(index, side)),
                ),
            )
            .children(differences.iter().enumerate().map(|(index, difference)| {
                let id = format!("compare-path-part:{index}");
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .pb(px(8.))
                    .border_b_1()
                    .border_color(Tokens::border())
                    .child(ui::muted(div()).child(text(id.clone(), &difference.label)))
                    .children(ROLES.iter().zip(&difference.values).enumerate().map(
                        |(side, (role, value))| {
                            text(format!("{id}:{side}"), &format!("{role}: {value}"))
                        },
                    ))
            }))
            .child(ui::muted(ui::xs(
                "Configured routing and observed endpoint state. KubeCove does not send or observe requests.",
            )))
    }
}

fn side_card(index: usize, side: &Side) -> Div {
    let row = &side.row;
    let namespace = row.namespace.as_deref().unwrap_or_default();
    let id = format!("compare-path-side:{index}");
    let card = div()
        .flex()
        .flex_col()
        .min_w_0()
        .gap(px(4.))
        .p(px(8.))
        .rounded(px(8.))
        .border_1()
        .border_color(Tokens::border())
        .child(ui::medium(ui::xs(format!(
            "{} · {}",
            ROLES[index], row.cluster
        ))))
        .child(ui::muted(ui::xs(format!(
            "{} {namespace}/{}",
            row.kind, row.name
        ))));
    match &side.read {
        Fetch::Ready(path) => card.children(
            outcome(path)
                .iter()
                .enumerate()
                .map(|(line, said)| text(format!("{id}:{line}"), said)),
        ),
        Fetch::Failed(message) => {
            card.child(text(format!("{id}:failure"), message).text_color(Tokens::destructive()))
        }
        Fetch::Idle | Fetch::Loading { .. } => {
            card.child(ui::muted(ui::xs("Reading the configured path…")))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn path(cluster: &str, pods: &str, findings: serde_json::Value) -> RequestPath {
        let object =
            json!({ "apiVersion": "v1", "kind": "Service", "namespace": "shop", "name": "web" });
        serde_json::from_value(json!({
            "clusterContext": cluster, "kind": "Service", "namespace": "shop", "name": "web",
            "uid": "svc", "readAt": "", "routes": [], "omittedRoutes": 0, "omittedServices": 0,
            "services": [{
                "service": object, "serviceType": "ClusterIP", "summary": "", "findings": findings,
                "steps": [{ "label": "Pods", "value": pods, "objects": [], "omitted": 0 }]
            }]
        }))
        .unwrap()
    }

    // The same cases as `path-compare.test.ts`.
    #[test]
    fn only_parts_that_state_something_else_differ() {
        let ready = path("a", "1 matched, 1 ready", json!([]));
        let (headline, differences) = compare(&ready, &path("b", "0 matched", json!([])));
        assert_eq!(headline, "1 part of the configured path differs.");
        assert_eq!(
            differences,
            [Difference {
                label: "Pods".into(),
                values: ["1 matched, 1 ready".into(), "0 matched".into()],
            }]
        );
        let (headline, differences) = compare(&ready, &ready);
        assert_eq!(headline, "No difference found on the configured path.");
        assert_eq!(differences, []);
    }

    #[test]
    fn a_denied_read_on_both_sides_is_no_proof_of_the_same_path() {
        let denied = json!([{ "code": "readIncomplete", "severity": "unverified", "message": "Pods could not be listed" }]);
        let side = path("a", "Unverified: permission denied", denied);
        assert_eq!(
            compare(&side, &side).0,
            "No difference found on the configured path. Some parts could not be read, so more can differ."
        );
    }

    #[test]
    fn a_replaced_copy_is_refused() {
        let mut row: ResourceSummary = serde_json::from_value(json!({
            "kind": "Service", "cluster": "a", "name": "web", "namespace": "shop", "uid": "svc",
            "age": "", "health": "unknown"
        }))
        .unwrap();
        let read = || Ok(path("a", "0 matched", json!([])));
        assert!(accept(&row, read()).is_ok());
        row.uid = Some("before".into());
        assert!(accept(&row, read()).is_err());
    }
}
