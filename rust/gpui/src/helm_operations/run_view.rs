//! The run of a Helm operation: where it is, then the result of every step.

use super::model;
use super::parts::{alert, column, group, list, note, press, row, step, warning};
use super::run::Following;
use super::task::HelmTask;
use super::view::{Shown, labeled_state, lines_section, plain};
use crate::inspector::controls::Variant;
use crate::targets::TestSupportExt;
use crate::ui;
use gpui_kit::{AnyElement, Context, Div, Role, Window, div, prelude::*, px};
use kubecove_lib::models::{HelmOperationRun, PlanItemOutcome, PlanItemOutcomeState};
use std::time::Duration;

const RUN_LOST: &str = "KubeCove no longer has this run, so the result of its open steps is not known. Check the release before you start a new review.";
const UNCONFIRMED: &str = "An unconfirmed change may or may not have arrived. KubeCove does not send it again. Check it before you start a new review.";
const RUNS_ON: &str = "The run could not be read. It goes on without this view.";

impl HelmTask {
    fn run_objects(&self, items: &[PlanItemOutcome], cx: &mut Context<Self>) -> AnyElement {
        self.objects(
            items,
            (
                |item| model::object_title(&item.target),
                |item| model::outcome_state(item.state),
            ),
            |item| item.state == PlanItemOutcomeState::Unchanged,
            |item, _| {
                let id = &item.id;
                let message = item.message.clone();
                let body = message.map(|text| note(format!("helm-item-message:{id}"), text));
                (id.clone(), body.into_iter().collect())
            },
            cx,
        )
    }

    fn run_body(&self, run: &HelmOperationRun, cx: &mut Context<Self>) -> Div {
        let message = |id: String, message: &Option<String>| -> Vec<AnyElement> {
            message
                .iter()
                .map(|text| note(id.clone(), text.clone()))
                .collect()
        };
        let mut body = column(16.).child(lines_section(
            "Release record",
            vec![model::record_line(&run.record)],
            "",
            message("helm-record-message".into(), &run.record.message),
        ));
        let mut sections = Vec::new();
        let hooks = run.hooks.iter().map(|hook| {
            let id = format!("helm-hook:{}", hook.id);
            let title = model::hook_line(hook.event, &hook.target);
            let notes = message(format!("{id}:message"), &hook.message);
            (id, title, hook.state, notes)
        });
        sections.push(("helm-section:Hooks", "Hooks", hooks.collect::<Vec<_>>()));
        let crds = run.crds.iter().map(|crd| {
            let id = format!("helm-crd:{}", crd.id);
            let notes = message(format!("{id}:message"), &crd.message);
            (id, crd.name.clone(), crd.state, notes)
        });
        sections.push(("helm-section:CRDs", "CRDs", crds.collect()));
        for (section, title, outcomes) in sections {
            if outcomes.is_empty() {
                continue;
            }
            let mut lines = Vec::new();
            let mut rows = Vec::new();
            for (index, (id, name, state, notes)) in outcomes.into_iter().enumerate() {
                let state = model::outcome_state(state);
                lines.push(labeled_state(&name, state.1));
                rows.push(row(index == 0, None, id.into(), name, Some(state), notes));
            }
            body = body.child(group(section, title, &lines, vec![list(rows)]));
        }
        body.child(self.run_objects(&run.items, cx))
    }

    pub(super) fn run_phase(&self, following: &Following, cx: &mut Context<Self>) -> Shown {
        let run = &following.run;
        let (tone, title) = model::run_title(run, following.lost);
        let message = if following.lost {
            RUN_LOST.to_owned()
        } else {
            model::run_message(run)
        };
        let status = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .child(ui::status_badge(tone, title).flex_none())
            .child(ui::xs(message.clone()).flex_1().min_w(px(200.)))
            .id("helm-run-status")
            .test_support()
            .role(Role::Status)
            .aria_label(title)
            .aria_description(message)
            .into_any_element();
        let timestamp = |value: &str| {
            crate::model::exact_timestamp(value, self.timezone).unwrap_or_else(|| value.to_owned())
        };
        let mut timing = format!("Started {}", timestamp(&run.started_at));
        if let Some(end) = &run.finished_at {
            timing.push_str(&format!(", ended {}", timestamp(end)));
        }
        let mut head = vec![
            plain(
                "helm-run-context",
                format!("Context: {}", run.target.cluster_context),
            ),
            status,
            plain("helm-run-timing", timing),
        ];
        if model::has(run, PlanItemOutcomeState::Unconfirmed) {
            head.push(warning("helm-unconfirmed", UNCONFIRMED));
        }
        if let Some(error) = &following.contact {
            head.push(alert("helm-run-contact", format!("{RUNS_ON} {error}")));
        }
        if let Some(error) = &following.stop_error {
            head.push(alert("helm-stop-error", error.clone()));
        }
        let active = following.active();
        let mut buttons = Vec::new();
        if following.contact.is_some() {
            buttons.push(press(
                "helm-run-check",
                "Check again",
                Variant::Outline,
                28.,
                true,
                cx,
                |this, _, cx| this.poll(Duration::ZERO, cx),
            ));
        }
        // On its page the form starts again, because the page itself has a way back.
        let (leave, label): (fn(&mut Self, &mut Window, &mut Context<Self>), _) =
            match (active, self.embedded) {
                (true, _) => (Self::close, "Hide"),
                (false, true) => (Self::another, "Install another chart"),
                (false, false) => (Self::close, "Close"),
            };
        buttons.push(step("helm-close", label, Variant::Outline, true, leave, cx));
        // Without a written record there is no release to open.
        let installed = run.record.state == PlanItemOutcomeState::Applied;
        if self.embedded && !active && !following.lost && installed {
            buttons.push(step(
                "helm-open-release",
                "Open release",
                Variant::Default,
                true,
                Self::open_release,
                cx,
            ));
        }
        if active {
            let can_stop = following.can_stop();
            buttons.push(step(
                "helm-stop",
                if can_stop { "Stop" } else { "Stopping" },
                Variant::Destructive,
                can_stop,
                Self::stop,
                cx,
            ));
        }
        Shown {
            head,
            body: self.run_body(run, cx),
            foot_note: active.then(|| {
                note(
                    "helm-stop-note",
                    "A stop lets the current step finish and leaves the later ones out.",
                )
            }),
            buttons,
        }
    }
}
