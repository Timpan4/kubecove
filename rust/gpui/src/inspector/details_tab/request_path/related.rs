//! Where a finding leads: the rollout change, Events and logs of its exact Pods, all for one
//! time, mirroring `RequestPathRelated.svelte`.

use super::super::diagnosis::{DiagnosisState, OpenOn};
use super::{Inspector, Variant, button, more, text};
use crate::model::exact_timestamp;
use crate::preferences::TimestampTimezone;
use crate::targets::TestSupportExt;
use crate::theme::Tokens;
use crate::ui;
use gpui_kit::{Context, Div, SharedString, div, prelude::*, px};
use kubecove_lib::models::{DeliveryObjectRef, PathChange, PathObject, PathRelated};

/// `changeText` in `request-path-model.ts`.
fn change_text(change: &PathChange, time: impl Fn(&str) -> String) -> String {
    let name = format!("{} {}", change.workload.kind, change.workload.name);
    let revision = change.revision.as_ref().map_or(name.clone(), |revision| {
        format!("Revision {revision} of {name}")
    });
    match &change.created_at {
        Some(created) => format!("{revision}. ReplicaSet created {}.", time(created)),
        None => format!("{revision}."),
    }
}

/// What the buttons of one block share.
struct Links<'a> {
    id: &'a str,
    cluster: &'a str,
    /// One object is being read, so no other opens.
    opening: bool,
}

impl Links<'_> {
    /// The label is unique on the panel, because it names the object.
    fn button(
        &self,
        what: &str,
        object: &PathObject,
        label: &'static str,
        on: OpenOn,
        cx: &mut Context<Inspector>,
    ) -> impl IntoElement + use<> {
        let name = format!("{label} of {} {}", object.kind, object.name);
        let target = DeliveryObjectRef {
            cluster: self.cluster.to_owned(),
            api_version: Some(object.api_version.clone()),
            kind: object.kind.clone(),
            namespace: Some(object.namespace.clone()),
            name: object.name.clone(),
            uid: object.uid.clone(),
        };
        button(Variant::Outline, 24., self.opening)
            .id(SharedString::from(format!("{}:{what}", self.id)))
            .test_support()
            .role(gpui_kit::Role::Button)
            .aria_label(name)
            .child(ui::xs(label))
            .when(!self.opening, |control| {
                control.on_click(cx.listener(move |this, _, window, cx| {
                    this.open_exact_target(target.clone(), on.clone(), window, cx);
                }))
            })
    }
}

/// Whether the block has a button for `target`.
fn names(related: &PathRelated, target: &DeliveryObjectRef) -> bool {
    let change = related.change.as_ref().map(|change| &change.workload);
    related.pods.iter().chain(change).any(|object| {
        object.kind == target.kind
            && object.name == target.name
            && Some(&object.namespace) == target.namespace.as_ref()
    })
}

fn line(content: impl IntoElement) -> Div {
    div()
        .flex()
        .items_start()
        .justify_between()
        .gap(px(8.))
        .child(div().flex_1().min_w_0().child(content))
}

pub(super) fn block(
    id: &str,
    related: &PathRelated,
    cluster: &str,
    timezone: TimestampTimezone,
    diagnosis: &DiagnosisState,
    cx: &mut Context<Inspector>,
) -> Div {
    let time = |value: &str| exact_timestamp(value, timezone).unwrap_or_else(|| value.to_owned());
    let links = Links {
        id,
        cluster,
        opening: diagnosis.opening(),
    };
    let window = related.window.as_ref().map(|window| {
        let (start, end) = (time(&window.start), time(&window.end));
        ui::muted(ui::xs(format!(
            "Events and logs open from {start} to {end}."
        )))
    });
    let change = related.change.as_ref().map(|change| {
        let on = OpenOn::Revisions;
        line(text(format!("{id}:change"), &change_text(change, time))).child(links.button(
            "revisions",
            &change.workload,
            "Compare revisions",
            on,
            cx,
        ))
    });
    let pods: Vec<_> = related
        .pods
        .iter()
        .enumerate()
        .map(|(index, pod)| {
            let logs = OpenOn::LogsDuring(related.window.clone());
            let events = OpenOn::Events(related.window.clone());
            line(ui::xs(format!("Pod {}", pod.name)))
                .child(links.button(&format!("events:{index}"), pod, "Events", events, cx))
                .child(links.button(&format!("logs:{index}"), pod, "Logs", logs, cx))
        })
        .collect();
    let gaps = related.gaps.iter().enumerate();
    // Next to the button, because the rest of the path can fill the panel.
    let failure = diagnosis
        .target_failure()
        .filter(|(target, _)| names(related, target))
        .map(|(_, failure)| {
            text(format!("{id}:failure"), failure).text_color(Tokens::destructive())
        });
    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .p(px(10.))
        .rounded(px(8.))
        .border_1()
        .border_color(Tokens::border())
        .child(ui::semibold(div()).child(text(
            format!("{id}:title"),
            "Rollout change, Events and logs",
        )))
        .children(window)
        .children(change)
        .children(pods)
        .children(more(related.omitted, "more Pods not shown."))
        .children(
            gaps.map(|(index, gap)| ui::muted(div()).child(text(format!("{id}:gap:{index}"), gap))),
        )
        .children(failure)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failure_shows_only_in_the_block_that_names_the_object() {
        let object = |kind: &str, name: &str| PathObject {
            api_version: "v1".into(),
            kind: kind.into(),
            namespace: "shop".into(),
            name: name.into(),
            uid: None,
            detail: None,
        };
        let related = PathRelated {
            change: Some(PathChange {
                workload: object("Deployment", "web"),
                revision: None,
                created_at: None,
            }),
            pods: vec![object("Pod", "web-1")],
            window: None,
            omitted: 0,
            gaps: Vec::new(),
        };
        let asked = |kind: &str, namespace: &str, name: &str| {
            let target = DeliveryObjectRef {
                cluster: "dev".into(),
                api_version: None,
                kind: kind.into(),
                namespace: Some(namespace.into()),
                name: name.into(),
                uid: None,
            };
            names(&related, &target)
        };
        assert!(asked("Pod", "shop", "web-1"));
        assert!(asked("Deployment", "shop", "web"));
        assert!(!asked("Pod", "other", "web-1"));
        assert!(!asked("Pod", "shop", "web-2"));
    }

    #[test]
    fn a_change_states_only_what_was_read() {
        let mut change = PathChange {
            workload: PathObject {
                api_version: "apps/v1".into(),
                kind: "Deployment".into(),
                namespace: "shop".into(),
                name: "web".into(),
                uid: Some("uid".into()),
                detail: None,
            },
            revision: Some("4".into()),
            created_at: Some("09:30".into()),
        };
        let words = |change: &PathChange| change_text(change, str::to_owned);
        assert_eq!(
            words(&change),
            "Revision 4 of Deployment web. ReplicaSet created 09:30."
        );
        change.revision = None;
        change.created_at = None;
        assert_eq!(words(&change), "Deployment web.");
    }
}
