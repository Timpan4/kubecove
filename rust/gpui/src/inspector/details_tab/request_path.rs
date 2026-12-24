//! The configured path of a Service or Ingress, mirroring `RequestPath.svelte`.
//! The backend writes the wording, so both clients explain a break the same way.

mod related;

use super::super::Inspector;
use super::super::controls::{Variant, button};
use super::super::detail::{Detail, ResourceDetail};
use super::super::loading::LoadingDelays;
use super::super::surface::left_rule;
use super::diagnosis::DiagnosisState;
use crate::model::exact_timestamp;
use crate::preferences::TimestampTimezone;
use crate::targets::TestSupportExt;
use crate::theme::{Palette, Tokens};
use crate::ui::{self, Tone};
use gpui_kit::{Context, Div, FontWeight, Hsla, SharedString, div, prelude::*, px};
use kubecove_lib::models::{
    PathFinding, PathFindingSeverity, PathObject, PathStep, RequestPath, RequestRoute,
    ResourceFields, ResourceSummary, ServicePath, redact_sensitive_detail,
};

/// `canFollowRequest` in `request-path-model.ts`.
pub(in crate::inspector) fn can_follow(resource: &ResourceSummary) -> bool {
    let api_version = match resource.kind.as_str() {
        "Service" => "v1",
        "Ingress" => "networking.k8s.io/v1",
        _ => return false,
    };
    resource.dynamic != Some(true)
        && resource.namespace.is_some()
        && resource
            .api_version
            .as_deref()
            .is_none_or(|version| version == api_version)
}

/// `pathObjectResource`: the row to open, in the context the path was read from.
fn object_resource(object: &PathObject, cluster: &str) -> ResourceSummary {
    // EndpointSlices have no built-in details view, so they open as a discovered kind.
    let discovered = object.kind == "EndpointSlice";
    ResourceSummary::from(ResourceFields {
        kind: object.kind.clone(),
        cluster: cluster.to_owned(),
        name: object.name.clone(),
        namespace: Some(object.namespace.clone()),
        age: String::new(),
        api_version: Some(object.api_version.clone()),
        group: discovered.then(|| "discovery.k8s.io".into()),
        version: discovered.then(|| "v1".into()),
        plural: discovered.then(|| "endpointslices".into()),
        namespaced: discovered.then_some(true),
        dynamic: discovered.then_some(true),
        uid: object.uid.clone(),
        health: Default::default(),
        health_assessment: Default::default(),
        created_at: None,
        status: None,
        ready: None,
        restarts: None,
        owner_ref: None,
        controller_owner: None,
        argo_app: None,
        helm_release: None,
        git_ops_ownership_partial: false,
        git_ops_owner: None,
        printer: None,
    })
}

impl Inspector {
    /// Reads the path of the open Service or Ingress. A refresh keeps the last path.
    pub(in crate::inspector) fn load_request_path(&mut self, cx: &mut Context<Self>) {
        let Detail::Ready(detail) = &mut self.detail else {
            return;
        };
        if !can_follow(&detail.data.summary) || detail.request_path.fetching() {
            return;
        }
        let mut resource = detail.data.summary.clone();
        if let Some(uid) = &detail.listed_uid {
            resource.uid = Some(uid.clone());
        }
        let read = self
            .timings
            .measure("get_request_path", self.backend.request_path(resource));
        // The task lives in this detail, so a result never reaches the next one.
        detail.request_path.start(cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                if let Detail::Ready(detail) = &mut this.detail {
                    detail.request_path.settle(result);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

pub(super) fn section(
    detail: &ResourceDetail,
    timezone: TimestampTimezone,
    loading: &LoadingDelays,
    cx: &mut Context<Inspector>,
) -> Option<Div> {
    let summary = &detail.data.summary;
    if !can_follow(summary) {
        return None;
    }
    let query = &detail.request_path;
    let phase = loading.phase("request-path", query.pending());
    let section = div()
        .flex()
        .flex_col()
        .gap(px(12.))
        .p(px(12.))
        .rounded(px(8.))
        .border_1()
        .border_color(Tokens::border())
        .bg(Tokens::background().opacity(0.7))
        .child(header(query.fetching(), cx));
    let path = match query.settled() {
        _ if phase.shown() => {
            return Some(section.child(ui::muted(ui::xs("Following the configured path…"))));
        }
        _ if !phase.ready() => return Some(section),
        None => return Some(section),
        Some(Err(error)) => {
            let message = format!(
                "Could not follow the configured path: {}",
                redact_sensitive_detail(&error.message)
            );
            return Some(section.child(
                text("request-path-error".to_owned(), &message).text_color(Tokens::destructive()),
            ));
        }
        Some(Ok(path)) => path,
    };
    Some(
        section
            .when(query.refresh_error().is_some(), |section| {
                section.child(
                    text(
                        "request-path-stale".to_owned(),
                        "Could not refresh the path. Showing the last successful read.",
                    )
                    .text_color(Tokens::destructive()),
                )
            })
            .children(routes(path, &summary.cluster, cx))
            .children(
                path.services
                    .iter()
                    .enumerate()
                    .map(|(index, service)| {
                        service_path(index, service, path, (timezone, &detail.diagnosis), cx)
                    }),
            )
            .children(more(path.omitted_services, "more Services are not followed."))
            .child(ui::muted(div()).child(text(
                "request-path-scope".to_owned(),
                "Configured routing and observed endpoint state. KubeCove does not send or observe requests.",
            )))
            .child(ui::muted(ui::xs(format!(
                "Read at {}",
                exact_timestamp(&path.read_at, timezone).unwrap_or_else(|| path.read_at.clone())
            )))),
    )
}

fn header(fetching: bool, cx: &mut Context<Inspector>) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .child(
            ui::muted(ui::caps("Configured path", 12.))
                .id("request-path-title")
                .test_support()
                .aria_label("Configured path"),
        )
        .child(
            button(Variant::Ghost, 24., fetching)
                .w(px(24.))
                .px_0()
                .id("request-path-refresh")
                .test_support()
                .role(gpui_kit::Role::Button)
                .aria_label("Refresh configured path")
                .child(ui::icon("refresh-cw", 12., Tokens::foreground()))
                .on_click(cx.listener(|this, _, _, cx| this.load_request_path(cx))),
        )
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

fn more(omitted: usize, what: &str) -> Option<Div> {
    (omitted > 0).then(|| ui::muted(ui::xs(format!("{omitted} {what}"))))
}

fn routes(path: &RequestPath, cluster: &str, cx: &mut Context<Inspector>) -> Vec<Div> {
    if path.kind != "Ingress" {
        return Vec::new();
    }
    if path.routes.is_empty() {
        return vec![ui::muted(ui::xs("This Ingress declares no routes."))];
    }
    let mut rows: Vec<_> = path
        .routes
        .iter()
        .enumerate()
        .map(|(index, route)| route_row(index, route, cluster, cx))
        .collect();
    rows.extend(more(path.omitted_routes, "more routes are not shown."));
    rows
}

fn route_row(
    index: usize,
    route: &RequestRoute,
    cluster: &str,
    cx: &mut Context<Inspector>,
) -> Div {
    let id = format!("request-route:{index}");
    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .p(px(10.))
        .rounded(px(8.))
        .border_1()
        .border_color(Tokens::border())
        .child(ui::semibold(div()).child(text(id.clone(), &route.label)))
        .child(ui::muted(div()).child(text(format!("{id}:backend"), &route.backend)))
        .children(
            route
                .finding
                .as_ref()
                .map(|finding| finding_card(&id, finding, cluster, cx)),
        )
        .children(
            route
                .clear
                .as_ref()
                .map(|clear| text(format!("{id}:clear"), clear)),
        )
}

/// The findings of a Service that none of its own routes already shows, as
/// `unexplainedFindings` in `request-path-model.ts`.
fn unexplained_findings<'a>(path: &RequestPath, item: &'a ServicePath) -> Vec<&'a PathFinding> {
    let explained = |finding: &PathFinding| {
        path.routes.iter().any(|route| {
            route.service.as_ref() == Some(&item.service.name)
                && route.finding.as_ref() == Some(finding)
        })
    };
    item.findings
        .iter()
        .filter(|finding| !explained(finding))
        .collect()
}

fn service_path(
    index: usize,
    item: &ServicePath,
    path: &RequestPath,
    (timezone, diagnosis): (TimestampTimezone, &DiagnosisState),
    cx: &mut Context<Inspector>,
) -> Div {
    let cluster = path.cluster_context.as_str();
    let id = format!("request-service:{index}");
    let ingress = path.kind == "Ingress";
    // Each route of an Ingress already states its own outcome.
    let heading = if ingress {
        format!("Service {}/{}", item.service.namespace, item.service.name)
    } else {
        item.summary.clone()
    };
    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .when(ingress, |block| {
            block
                .pt(px(12.))
                .border_t_1()
                .border_color(Tokens::border())
                .child(open_button(
                    format!("{id}:open"),
                    &item.service,
                    cluster,
                    cx,
                ))
        })
        .child(ui::semibold(div()).child(text(format!("{id}:summary"), &heading)))
        .children(
            item.note
                .as_ref()
                .map(|note| ui::muted(div()).child(text(format!("{id}:note"), note))),
        )
        .children(
            unexplained_findings(path, item)
                .into_iter()
                .enumerate()
                .map(|(position, finding)| {
                    finding_card(&format!("{id}:finding:{position}"), finding, cluster, cx)
                }),
        )
        .children(item.related.as_ref().map(|related| {
            let id = format!("{id}:related");
            related::block(&id, related, cluster, timezone, diagnosis, cx)
        }))
        .child(
            div().children(item.steps.iter().enumerate().map(|(position, step)| {
                let last = position + 1 == item.steps.len();
                step_row(&format!("{id}:step:{position}"), step, cluster, cx)
                    .when(!last, |row| row.border_b_1().border_color(Tokens::border()))
            })),
        )
}

fn step_row(id: &str, step: &PathStep, cluster: &str, cx: &mut Context<Inspector>) -> Div {
    div()
        .flex()
        .gap(px(8.))
        .py(px(6.))
        .child(
            ui::muted(ui::xs(step.label.clone()))
                .w(px(112.))
                .flex_none(),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(ui::semibold(div()).child(text(id.to_owned(), &step.value)))
                .children(step.objects.iter().enumerate().map(|(index, object)| {
                    let resource = object_resource(object, cluster);
                    div()
                        .mt(px(4.))
                        .child(
                            ui::xs(object.name.clone())
                                .p(px(1.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(Tokens::foreground())
                                .underline()
                                .text_decoration_color(Tokens::muted_foreground().opacity(0.4))
                                .id(SharedString::from(format!("{id}:object:{index}")))
                                .test_support()
                                .role(gpui_kit::Role::Button)
                                .aria_label(format!("{} {}", object.kind, object.name))
                                .cursor_pointer()
                                .hover(|name| name.text_decoration_color(Tokens::foreground()))
                                .on_click(open_listener(resource, cx)),
                        )
                        .children(
                            object
                                .detail
                                .as_ref()
                                .map(|detail| ui::muted(ui::xs(detail.clone()))),
                        )
                }))
                .children(more(step.omitted, "more not shown.").map(|note| note.mt(px(4.)))),
        )
}

/// The label and badge tone, then the rule and fill of `incidentToneClass`.
fn severity(severity: PathFindingSeverity) -> (&'static str, Tone, Hsla, Hsla) {
    match severity {
        PathFindingSeverity::Break => (
            "First break",
            Tone::Error,
            Palette::red500(1.),
            Palette::red500(0.05),
        ),
        PathFindingSeverity::Warning => (
            "Warning",
            Tone::Warning,
            Palette::amber500(1.),
            Palette::amber500(0.05),
        ),
        PathFindingSeverity::Unverified => (
            "Unverified",
            Tone::Neutral,
            Tokens::muted(),
            Tokens::background().opacity(0.5),
        ),
    }
}

fn finding_card(
    id: &str,
    finding: &PathFinding,
    cluster: &str,
    cx: &mut Context<Inspector>,
) -> Div {
    let (label, tone, rule, fill) = severity(finding.severity);
    div()
        .relative()
        .flex()
        .flex_col()
        .items_start()
        .gap(px(6.))
        .pl(px(14.))
        .pr(px(10.))
        .py(px(6.))
        .rounded(px(8.))
        .border_t_1()
        .border_r_1()
        .border_b_1()
        .border_color(Tokens::border())
        .bg(fill)
        .child(left_rule(rule, 4., 7.))
        .child(ui::status_badge(tone, label))
        .child(text(format!("{id}:message"), &finding.message))
        .children(
            finding
                .next
                .as_ref()
                .map(|next| open_button(format!("{id}:next"), next, cluster, cx)),
        )
}

fn open_button(
    id: String,
    object: &PathObject,
    cluster: &str,
    cx: &mut Context<Inspector>,
) -> impl IntoElement + use<> {
    let label = format!("Open {} {}", object.kind, object.name);
    let resource = object_resource(object, cluster);
    button(Variant::Outline, 24., false)
        .max_w_full()
        .self_start()
        .id(SharedString::from(id))
        .test_support()
        .role(gpui_kit::Role::Button)
        .aria_label(label.clone())
        .child(div().min_w_0().truncate().child(label))
        .on_click(open_listener(resource, cx))
}

fn open_listener(
    resource: ResourceSummary,
    cx: &mut Context<Inspector>,
) -> impl Fn(&gpui_kit::ClickEvent, &mut gpui_kit::Window, &mut gpui_kit::App) + 'static {
    cx.listener(move |this, _, window, cx| {
        let resource = resource.clone();
        this.navigate_or_defer(window, cx, move |this, window, cx| {
            this.open_resource(resource, window, cx);
        });
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn object(kind: &str, api_version: &str) -> PathObject {
        PathObject {
            api_version: api_version.into(),
            kind: kind.into(),
            namespace: "shop".into(),
            name: "web".into(),
            uid: Some("uid".into()),
            detail: None,
        }
    }

    #[test]
    fn path_objects_keep_their_context_and_uid_and_slices_open_as_a_discovered_kind() {
        let pod = object_resource(&object("Pod", "v1"), "staging");
        assert_eq!(
            (pod.cluster.as_str(), pod.uid.as_deref()),
            ("staging", Some("uid"))
        );
        assert_eq!(pod.dynamic, None);
        let slice = object_resource(&object("EndpointSlice", "discovery.k8s.io/v1"), "staging");
        assert_eq!(slice.dynamic, Some(true));
        assert_eq!(slice.plural.as_deref(), Some("endpointslices"));
    }

    #[test]
    fn a_route_hides_only_the_findings_of_its_own_service() {
        let denied = PathFinding {
            code: kubecove_lib::models::PathFindingCode::ReadIncomplete,
            severity: PathFindingSeverity::Unverified,
            message: "Pods could not be listed".into(),
            next: None,
        };
        let path = RequestPath {
            cluster_context: "staging".into(),
            kind: "Ingress".into(),
            namespace: "shop".into(),
            name: "web".into(),
            uid: None,
            read_at: String::new(),
            routes: vec![RequestRoute {
                label: "/".into(),
                backend: "Service web port 80".into(),
                service: Some("web".into()),
                finding: Some(denied.clone()),
                clear: None,
            }],
            omitted_routes: 0,
            services: vec![],
            omitted_services: 0,
        };
        let mut service = ServicePath {
            service: object("Service", "v1"),
            service_type: "ClusterIP".into(),
            note: None,
            summary: String::new(),
            findings: vec![denied.clone()],
            steps: vec![],
            related: None,
        };
        assert!(unexplained_findings(&path, &service).is_empty());
        service.service.name = "other".into();
        assert_eq!(unexplained_findings(&path, &service), [&denied]);
    }

    #[test]
    fn a_custom_kind_named_service_is_not_followed() {
        let mut service = object_resource(&object("Service", "v1"), "staging");
        assert!(can_follow(&service));
        service.api_version = Some("serving.knative.dev/v1".into());
        assert!(!can_follow(&service));
    }
}
