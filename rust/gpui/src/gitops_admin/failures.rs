//! The failures several deliveries share, grouped by cause. Everyone may see them: Rust names only
//! objects the user may read.

use super::super::Inspector;
use super::super::controls::{Variant, button};
use super::super::delivery_trace::object_resource;
use super::{line, model, region};
use crate::gitops_surface::Provider;
use crate::targets::TestSupportExt;
use crate::theme::{Palette, Tokens};
use crate::ui::{self, Tone};
use gpui_kit::{AnyElement, Context, Div, Role, SharedString, div, prelude::*, px};
use kubecove_lib::models::{
    DeliveryObjectRef, GitOpsFailureGroup, GitOpsProvider, GitOpsSharedFailures,
};

/// One affected object, or one with a failure of its own.
struct Consumer<'a> {
    object: &'a DeliveryObjectRef,
    label: String,
    state: Option<(Tone, &'static str)>,
    lines: Vec<String>,
}

fn rows() -> Div {
    div()
        .rounded(px(8.))
        .border_1()
        .border_color(Tokens::border())
        .flex()
        .flex_col()
}

impl Inspector {
    pub(super) fn shared_failures_view(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let query = &self.gitops_admin.failures;
        let (status, ready) = self.admin_read_state(
            query,
            "gitops-admin-failures-loading",
            "Loading shared failures",
            (
                "Shared failures could not load",
                "Shared failures could not refresh",
            ),
            cx,
        );
        let mut views: Vec<AnyElement> = status.into_iter().collect();
        let Some(found) = query.data().filter(|_| ready) else {
            return views;
        };
        for (provider, name) in [
            (GitOpsProvider::Argo, Provider::Argo.label()),
            (GitOpsProvider::Flux, Provider::Flux.label()),
        ] {
            views.extend(self.provider_failures(found, provider, name, cx));
        }
        if found.groups.is_empty() && found.independent.is_empty() {
            let absent = if found.complete {
                "No object reports a failure."
            } else {
                "No failure was found in what could be read."
            };
            views.push(line("gitops-admin-no-failures", absent.to_owned()));
        }
        // The gaps name no provider, and a page without any failure needs them most.
        if !found.complete {
            views.push(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(ui::status_badge(Tone::Warning, "Missing coverage").self_start())
                    .child(ui::xs("Some affected objects may be missing."))
                    .children(
                        model::gaps(&found.read_gaps)
                            .into_iter()
                            .enumerate()
                            .map(|(index, gap)| line(format!("gitops-admin-gap:{index}"), gap)),
                    )
                    .id("gitops-admin-incomplete")
                    .test_support()
                    .role(Role::Group)
                    .aria_label("Missing coverage")
                    .into_any_element(),
            );
        }
        views
    }

    fn provider_failures(
        &self,
        found: &GitOpsSharedFailures,
        provider: GitOpsProvider,
        name: &'static str,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let groups: Vec<_> = found
            .groups
            .iter()
            .filter(|group| group.cause.provider == provider)
            .collect();
        let independent: Vec<_> = found
            .independent
            .iter()
            .filter(|failure| failure.provider == provider)
            .collect();
        if groups.is_empty() && independent.is_empty() {
            return None;
        }
        let title = format!("{name} shared failures");
        let own = (!independent.is_empty()).then(|| {
            let last = independent.len() - 1;
            let mut list = rows();
            for (index, failure) in independent.iter().enumerate() {
                let consumer = Consumer {
                    object: &failure.object,
                    label: format!(
                        "Open {} · {}",
                        model::object_label(&failure.object),
                        failure.message
                    ),
                    state: None,
                    lines: vec![failure.message.clone()],
                };
                let id = format!("gitops-admin-consumer:{name}:independent:{index}");
                list = list.child(consumer_row(id, consumer, index == last, cx));
            }
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(ui::medium(ui::xs("Independent failures")))
                .child(list)
                .id(SharedString::from(format!(
                    "gitops-admin-group:{name}:independent"
                )))
                .test_support()
                .role(Role::Group)
                .aria_label("Independent failures")
        });
        Some(
            region(format!("gitops-admin-failures:{name}"), title.clone())
                .test_support()
                .role(Role::Region)
                .aria_label(title)
                .children(
                    groups
                        .into_iter()
                        .map(|group| self.failure_group(name, group, cx)),
                )
                .children(own)
                .into_any_element(),
        )
    }

    fn failure_group(
        &self,
        provider: &str,
        group: &GitOpsFailureGroup,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = format!("{provider}:{}", group.id);
        // Without a readable object there is nothing to show.
        let empty = group.affected.is_empty();
        let open = !empty && self.gitops_admin.open.contains(&group.id);
        let affected = format!("{} affected", group.affected.len());
        let verb = if open { "Hide" } else { "Show" };
        let id = group.id.clone();
        let toggle = button(Variant::Ghost, 24., false)
            .ml_auto()
            .child(ui::icon(
                if open {
                    "chevron-down"
                } else {
                    "chevron-right"
                },
                12.,
                Tokens::foreground(),
            ))
            .child(format!("{verb} objects"))
            .id(SharedString::from(format!("gitops-admin-toggle:{key}")))
            .test_support()
            .role(Role::Button)
            .aria_label(format!("{verb} objects affected by {}", group.cause.label))
            .aria_expanded(open)
            .on_click(cx.listener(move |this, _, _, cx| {
                let causes = &mut this.gitops_admin.open;
                if !causes.remove(&id) {
                    causes.insert(id.clone());
                }
                cx.notify();
            }));
        let since = group.since.as_deref().map(|value| {
            let time = super::super::preferences::format_timestamp(
                value,
                crate::preferences::TimestampTimezone::Utc,
                "%Y-%m-%d %H:%M",
            )
            .unwrap_or_else(|| value.to_owned());
            format!("Since {time}")
        });
        let list = open.then(|| {
            let last = group.affected.len().saturating_sub(1);
            let mut list = rows();
            for (index, consumer) in group.affected.iter().enumerate() {
                // The group already says what most of its objects report.
                let message = consumer
                    .message
                    .clone()
                    .filter(|message| *message != group.message);
                let row = Consumer {
                    object: &consumer.object,
                    label: model::consumer_label(consumer),
                    state: Some(model::consumer_state(consumer.state)),
                    lines: message
                        .into_iter()
                        .chain(model::waits_for(consumer))
                        .collect(),
                };
                let id = format!("gitops-admin-consumer:{key}:{index}");
                list = list.child(consumer_row(id, row, index == last, cx));
            }
            list
        });
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_x(px(8.))
                    .gap_y(px(4.))
                    .child(
                        ui::status_badge(Tone::Error, affected.clone())
                            .id(SharedString::from(format!("gitops-admin-affected:{key}")))
                            .test_support()
                            .aria_label(affected),
                    )
                    .child(ui::medium(ui::xs(group.cause.label.clone())).min_w_0())
                    .children(since.map(|since| {
                        ui::muted(ui::xs(since.clone()))
                            .id(SharedString::from(format!("gitops-admin-since:{key}")))
                            .test_support()
                            .aria_label(since)
                    }))
                    .children((!empty).then_some(toggle)),
            )
            .child(
                ui::xs(group.message.clone())
                    .min_w_0()
                    .id(SharedString::from(format!("gitops-admin-message:{key}")))
                    .test_support()
                    .aria_label(group.message.clone()),
            )
            .children(group.hidden.as_ref().map(|hidden| {
                ui::xs(hidden.message.clone())
                    .text_color(Palette::amber300())
                    .min_w_0()
                    .id(SharedString::from(format!("gitops-admin-hidden:{key}")))
                    .test_support()
                    .aria_label(hidden.message.clone())
            }))
            .children(list)
            .id(SharedString::from(format!("gitops-admin-group:{key}")))
            .test_support()
            .role(Role::Group)
            .aria_label(group.cause.label.clone())
            .into_any_element()
    }
}

fn consumer_row(
    id: String,
    consumer: Consumer<'_>,
    last: bool,
    cx: &mut Context<Inspector>,
) -> AnyElement {
    let namespace = consumer.object.namespace.as_deref().unwrap_or_default();
    let name = format!("{namespace}/{}", consumer.object.name);
    let row = div()
        .px(px(10.))
        .py(px(6.))
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x(px(8.))
        .gap_y(px(2.))
        .when(!last, |row| row.border_b_1().border_color(Tokens::border()))
        .children(
            consumer
                .state
                .map(|(tone, state)| ui::status_badge(tone, state)),
        )
        .child(ui::muted(ui::xs(consumer.object.kind.clone())))
        .child(ui::medium(ui::xs(name)).min_w_0())
        .children(
            consumer
                .lines
                .into_iter()
                .map(|text| ui::muted(ui::xs(text)).min_w_0()),
        )
        .id(SharedString::from(id))
        .test_support()
        .aria_label(consumer.label);
    match object_resource(consumer.object) {
        Some(resource) => row
            .role(Role::Button)
            .cursor_pointer()
            .hover(|row| row.bg(Tokens::muted().opacity(0.5)))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open_resource_on(resource.clone(), None, window, cx);
            }))
            .into_any_element(),
        // KubeCove has no details for this kind.
        None => row.into_any_element(),
    }
}
