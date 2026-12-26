//! The drain entry on a Node's Actions tab (ADR 0046): the options, then a Plan that cordons the Node
//! and evicts its Pods one by one. Nothing is sent from here.

use super::Inspector;
use super::controls::{Variant, button};
use super::detail::{Detail, ResourceDetail};
use super::launcher_form::check_row;
use crate::targets::TestSupportExt;
use crate::theme::Tokens;
use crate::ui;
use gpui_kit::base::A11yDisabledExt;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::{
    AnyElement, AppContext, ClickEvent, Context, Div, Entity, Role, Window, div, prelude::*, px,
};
use kubecove_lib::models::{NodeDrainOptions, PlanIntent, PlanRequest, ResourceSummary};

const ABOUT: &str = "Cordons this Node, then evicts its Pods one by one. PodDisruptionBudgets are respected. The Node stays cordoned afterwards.";
/// The limit both clients check. The review checks the narrower ones of `plan_targets/drain.rs`.
// ADR 0046: a grace period of 0 is a forced delete, and a Pod is waited for at most an hour.
const MAX_GRACE_SECONDS: u32 = 86_400;
const MAX_POD_TIMEOUT_SECONDS: u32 = 3600;

/// The options of one Node, bound to its UID. A replaced Node starts over.
pub(super) struct DrainForm {
    context: String,
    uid: String,
    ignore_daemon_sets: bool,
    delete_empty_dir_data: bool,
    evict_unmanaged: bool,
    grace_period: Entity<InputState>,
    pod_timeout: Entity<InputState>,
    error: Option<String>,
}

type Choice = fn(&mut DrainForm) -> &mut bool;

const CHOICES: [(&str, &str, &str, Choice); 3] = [
    (
        "drain-ignore-daemon-sets",
        "Leave DaemonSet Pods in place",
        "Without this, a DaemonSet Pod on the Node blocks the drain.",
        |form| &mut form.ignore_daemon_sets,
    ),
    (
        "drain-delete-empty-dir",
        "Evict Pods with emptyDir data",
        "The data in their emptyDir volumes is lost.",
        |form| &mut form.delete_empty_dir_data,
    ),
    (
        "drain-evict-unmanaged",
        "Evict Pods without a controller",
        "Nothing creates these Pods again.",
        |form| &mut form.evict_unmanaged,
    ),
];

/// An empty field keeps the default, so it is left out of the request.
fn seconds(text: &str, most: u32) -> Result<Option<u32>, ()> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    // `parse` alone would take a leading plus.
    if !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(());
    }
    text.parse()
        .ok()
        .filter(|value| (1..=most).contains(value))
        .map(Some)
        .ok_or(())
}

fn timing(grace_period: &str, pod_timeout: &str) -> Result<(Option<i64>, Option<u32>), String> {
    let grace = seconds(grace_period, MAX_GRACE_SECONDS).map_err(|()| {
        format!("Grace period must be a whole number of seconds from 1 to {MAX_GRACE_SECONDS}.")
    })?;
    let timeout = seconds(pod_timeout, MAX_POD_TIMEOUT_SECONDS).map_err(|()| {
        format!(
            "Wait per Pod must be a whole number of seconds from 1 to {MAX_POD_TIMEOUT_SECONDS}."
        )
    })?;
    Ok((grace.map(i64::from), timeout))
}

/// The Node's UID. Without one there is no exact object to drain.
fn drainable(detail: &ResourceDetail) -> Option<&str> {
    let summary = &detail.data.summary;
    if summary.kind != "Node" || summary.dynamic == Some(true) {
        return None;
    }
    super::exec::details_uid(&detail.data).filter(|uid| !uid.is_empty())
}

/// Whether the Actions tab of this detail starts with the drain section.
pub(super) fn shows(detail: &ResourceDetail) -> bool {
    drainable(detail).is_some()
}

/// The Actions tab of a Node: the drain section, then `actions`. Any other detail has only those.
pub(super) fn above(
    inspector: &Inspector,
    detail: &ResourceDetail,
    actions: AnyElement,
    cx: &mut Context<Inspector>,
) -> AnyElement {
    let Some(form) = drainable(detail).and_then(|uid| {
        let context = &detail.data.summary.cluster;
        let form = inspector.plans.drain.as_ref();
        form.filter(|form| form.uid == uid && form.context == *context)
    }) else {
        return actions;
    };
    let section = div()
        .id("node-drain")
        .test_support()
        .role(Role::Region)
        .aria_label("Node drain")
        .flex()
        .flex_col()
        .gap(px(12.))
        .pb(px(16.))
        .mb(px(16.))
        .border_b_1()
        .border_color(Tokens::border())
        .child(ui::caps("Drain", 10.5))
        .child(ui::muted(ui::xs(ABOUT)))
        .child(options(
            form,
            &detail.data.summary,
            inspector.plan_active(cx),
            cx,
        ));
    div()
        .flex()
        .flex_col()
        .flex_none()
        .child(section)
        .child(actions)
        .into_any_element()
}

fn field(label: &'static str, input: Input) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .w(px(224.))
        .child(ui::muted(ui::xs(label)))
        .child(input.aria_label(label).h(px(28.)).text_xs())
}

fn options(
    form: &DrainForm,
    node: &ResourceSummary,
    busy: bool,
    cx: &mut Context<Inspector>,
) -> Div {
    let choices = [
        form.ignore_daemon_sets,
        form.delete_empty_dir_data,
        form.evict_unmanaged,
    ];
    let node = node.clone();
    let mut rows = Vec::new();
    for ((id, label, effect, choice), checked) in CHOICES.into_iter().zip(choices) {
        rows.push(
            div()
                .flex()
                .flex_col()
                .child(
                    check_row(id.into(), label, checked, busy)
                        .role(Role::CheckBox)
                        .aria_description(effect)
                        .when(!busy, |row| {
                            row.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                if let Some(form) = &mut this.plans.drain {
                                    let choice = choice(form);
                                    *choice = !*choice;
                                    cx.notify();
                                }
                            }))
                        })
                        .a11y_disabled(busy),
                )
                // Below the label, past the checkbox.
                .child(ui::muted(ui::xs(effect)).pl(px(32.))),
        );
    }
    div()
        .flex()
        .flex_col()
        .gap(px(12.))
        .children(rows)
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(12.))
                .child(field(
                    "Grace period in seconds",
                    Input::new(&form.grace_period)
                        .id("drain-grace-period")
                        .disabled(busy),
                ))
                .child(field(
                    "Wait per Pod in seconds",
                    Input::new(&form.pod_timeout)
                        .id("drain-pod-timeout")
                        .disabled(busy),
                )),
        )
        .children(form.error.clone().map(|error| {
            ui::xs(error.clone())
                .text_color(Tokens::destructive())
                .id("drain-error")
                .test_support()
                .role(Role::Alert)
                .aria_label(error)
        }))
        .child(
            div().flex().child(
                button(Variant::Outline, 24., busy)
                    .id("drain-review")
                    .test_support()
                    .role(Role::Button)
                    .aria_label("Review drain")
                    .child("Review drain")
                    .when(!busy, |button| {
                        button.on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            this.review_drain(&node, window, cx);
                        }))
                    })
                    .a11y_disabled(busy),
            ),
        )
}

impl Inspector {
    /// Starts the form of the open Node over when another Node opens. Runs before the detail
    /// renders, which cannot create the inputs itself.
    pub(super) fn sync_drain_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Detail::Ready(detail) = &self.detail else {
            return;
        };
        let Some(uid) = drainable(detail) else {
            return;
        };
        let context = &detail.data.summary.cluster;
        if (self.plans.drain.as_ref())
            .is_some_and(|form| form.uid == uid && form.context == *context)
        {
            return;
        }
        let (context, uid) = (context.clone(), uid.to_owned());
        let mut input =
            |hint: &'static str| cx.new(|cx| InputState::new(window, cx).placeholder(hint));
        self.plans.drain = Some(DrainForm {
            context,
            uid,
            // They stay either way. The two choices that lose something start off.
            ignore_daemon_sets: true,
            delete_empty_dir_data: false,
            evict_unmanaged: false,
            grace_period: input("Each Pod's own"),
            pod_timeout: input("Default"),
            error: None,
        });
    }

    fn review_drain(
        &mut self,
        node: &ResourceSummary,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(form) = &mut self.plans.drain else {
            return;
        };
        let read = |input: &Entity<InputState>| input.read(cx).value().to_string();
        let timing = timing(&read(&form.grace_period), &read(&form.pod_timeout));
        let (grace_period_seconds, pod_timeout_seconds) = match timing {
            Ok(timing) => timing,
            Err(error) => {
                form.error = Some(error);
                cx.notify();
                return;
            }
        };
        form.error = None;
        let request = PlanRequest {
            cluster_context: form.context.clone(),
            intent: PlanIntent::NodeDrain {
                node: node.name.clone(),
                uid: form.uid.clone(),
                options: NodeDrainOptions {
                    ignore_daemon_sets: form.ignore_daemon_sets,
                    delete_empty_dir_data: form.delete_empty_dir_data,
                    evict_unmanaged: form.evict_unmanaged,
                    grace_period_seconds,
                    pod_timeout_seconds,
                },
            },
            on_failure: Default::default(),
            yaml_encoding: Default::default(),
            kubeconfig_env_var: None,
        };
        cx.notify();
        self.open_plan("Node drain", request, window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::timing;

    #[test]
    fn an_empty_field_keeps_the_default_and_a_wrong_one_is_refused() {
        assert_eq!(timing("", " "), Ok((None, None)));
        assert_eq!(timing(" 30 ", "600"), Ok((Some(30), Some(600))));
        assert!(timing("0", "").is_err());
        assert!(timing("1.5", "").is_err());
        assert!(timing("", "0").is_err());
        assert!(timing("", "3601").is_err());
        assert!(timing("", "-1").is_err());
    }
}
