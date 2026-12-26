//! The review of a Helm operation: what it changes, and what only its hooks, CRDs and templates know.

use super::model;
use super::parts::{alert, column, group, list, note, press, row, step, warning};
use super::run::Lost;
use super::task::HelmTask;
use super::view::{HOOK, Shown, labeled_state, lines_section, plain};
use crate::inspector::controls::Variant;
use gpui_kit::{AnyElement, Context, Div, prelude::*};
use kubecove_lib::models::{
    HelmCrdState, HelmOperationKind, HelmOperationPreview, PlanItem, PlanItemReviewState,
};

const ORDER: &str = "Helm changes one object at a time. If a step fails, the later steps do not start and earlier changes stay.";
const HOOKS: &str = "Hooks run their own code. The object list does not predict what they do.";
const CRDS: &str =
    "The object list does not include CRDs or what other controllers do when a CRD changes.";
const START_LOST: &str = "The answer was lost, so this operation may or may not have started. KubeCove does not start it again. Check again, and check the release before you start a new review.";

impl HelmTask {
    fn review_objects(&self, items: &[PlanItem], cx: &mut Context<Self>) -> AnyElement {
        self.objects(
            items,
            (|item| model::object_title(&item.target), model::item_state),
            |item| item.review == PlanItemReviewState::Unchanged,
            |item, cx| {
                let id = &item.id;
                let mut body = Vec::new();
                if item.review == PlanItemReviewState::Ready {
                    body.push(note(format!("helm-item-effect:{id}"), item.effect.clone()));
                }
                body.extend(
                    model::item_notes(item)
                        .into_iter()
                        .enumerate()
                        .map(|(index, text)| warning(format!("helm-item-note:{id}:{index}"), text)),
                );
                if model::item_diff(item).is_some() {
                    let title = model::object_title(&item.target);
                    body.extend(self.diff(id, "Changes", &title, cx));
                }
                (id.clone(), body)
            },
            cx,
        )
    }

    fn review_hooks(&self, preview: &HelmOperationPreview, cx: &mut Context<Self>) -> AnyElement {
        const TITLE: &str = "Hooks";
        if preview.hooks.is_empty() {
            let none = if self.form.skip_hooks {
                "Hooks are skipped."
            } else {
                "This operation runs no hooks."
            };
            return lines_section(TITLE, Vec::new(), none, Vec::new());
        }
        let mut lines = Vec::new();
        let mut rows = Vec::new();
        for (index, hook) in preview.hooks.iter().enumerate() {
            let line = model::hook_line(hook.event, &hook.target);
            let id = &hook.id;
            let mut body = vec![note(
                format!("helm-hook-effect:{id}"),
                format!("{} {}", hook.effect, hook.cleanup),
            )];
            body.extend(
                hook.blocked_reason
                    .clone()
                    .map(|reason| alert(format!("helm-hook-blocked:{id}"), reason)),
            );
            body.extend(self.diff(&format!("{HOOK}{id}"), "Manifest", &line, cx));
            rows.push(row(
                index == 0,
                Some(index),
                format!("helm-hook:{id}").into(),
                line.clone(),
                None,
                body,
            ));
            lines.push(line);
        }
        group(
            "helm-section:Hooks",
            TITLE,
            &lines,
            vec![note("helm-hooks-note", HOOKS), list(rows)],
        )
    }

    /// The reviewed operation. While the start is on its way the review stays readable.
    fn review_body(&self, preview: &HelmOperationPreview, cx: &mut Context<Self>) -> Div {
        let mut body = column(16.);
        let owner_lines = preview
            .owners
            .iter()
            .map(|owner| labeled_state(&model::object_title(&owner.object), &owner.message))
            .collect();
        let owner_notes = preview
            .owners_gap
            .iter()
            .map(|gap| warning("helm-owners-gap", gap.clone()))
            .chain(preview.owners.iter().enumerate().map(|(index, owner)| {
                let source = format!("Durable source: {}", owner.durable_source);
                note(format!("helm-owner-source:{index}"), source)
            }))
            .collect();
        let nobody = if preview.owners_gap.is_some() {
            "The owner of this release is not known."
        } else {
            "No Flux or Argo CD owner was found."
        };
        body = body.child(lines_section(
            "Managed by",
            owner_lines,
            nobody,
            owner_notes,
        ));
        let chart = model::chart_lines(preview);
        if !chart.is_empty() {
            body = body.child(lines_section("Chart", chart, "", Vec::new()));
        }
        // A blocked review stopped before it compared anything, so an empty list proves nothing.
        let unread = preview.review_id.is_none() && preview.items.is_empty();
        let uninstall = preview.operation == HelmOperationKind::Uninstall;
        if !uninstall || !preview.values.is_empty() {
            let values = preview.values.iter().map(model::value_line).collect();
            let none = if unread {
                "The review stopped before it compared values."
            } else {
                "No value changes."
            };
            body = body.child(lines_section("Values", values, none, Vec::new()));
        }
        if unread {
            return body.child(lines_section(
                "Objects",
                Vec::new(),
                "The review stopped before it compared objects.",
                Vec::new(),
            ));
        }
        body = body
            .child(self.review_objects(&preview.items, cx))
            .child(self.review_hooks(preview, cx));
        if !uninstall || !preview.crds.is_empty() {
            let lines = preview
                .crds
                .iter()
                .map(|crd| labeled_state(&crd.name, model::crd_state(crd.state).1))
                .collect();
            let mut notes = vec![note("helm-crds-note", CRDS)];
            notes.extend(
                preview
                    .crds
                    .iter()
                    .filter(|crd| crd.state != HelmCrdState::Create)
                    .map(|crd| {
                        note(
                            format!("helm-crd-effect:{}", crd.id),
                            labeled_state(&crd.name, &crd.effect),
                        )
                    }),
            );
            body = body.child(lines_section(
                "CRDs",
                lines,
                "The chart has no CRDs of its own.",
                notes,
            ));
        }
        if !uninstall || !preview.lookups.is_empty() {
            let lines = preview.lookups.iter().map(model::lookup_line).collect();
            body = body.child(lines_section(
                "Cluster reads",
                lines,
                "The templates read nothing from the cluster.",
                Vec::new(),
            ));
        }
        body
    }

    fn review_head(preview: &HelmOperationPreview) -> Vec<AnyElement> {
        let mut head = vec![
            plain(
                "helm-review-context",
                format!("Context: {}", preview.target.cluster_context),
            ),
            plain("helm-review-effect", preview.effect.clone()),
        ];
        head.extend(
            preview
                .notices
                .iter()
                .enumerate()
                .map(|(index, text)| warning(format!("helm-notice:{index}"), text.clone())),
        );
        head
    }

    pub(super) fn review_phase(
        &self,
        preview: &HelmOperationPreview,
        error: Option<&str>,
        starting: bool,
        cx: &mut Context<Self>,
    ) -> Shown {
        let confirmable = preview.review_id.is_some();
        let mut head = Self::review_head(preview);
        if !confirmable {
            let reason = preview
                .blocked_reason
                .clone()
                .unwrap_or_else(|| "There is nothing to change.".into());
            head.push(alert("helm-review-blocked", reason));
        }
        head.extend(error.map(|error| alert("helm-review-error", error.to_owned())));
        let mut buttons = vec![
            step(
                "helm-close",
                "Close",
                Variant::Ghost,
                !starting,
                Self::close,
                cx,
            ),
            step(
                "helm-change",
                "Change",
                Variant::Outline,
                !starting,
                Self::change,
                cx,
            ),
        ];
        if confirmable {
            let deletes = preview.operation == HelmOperationKind::Uninstall;
            let label = if starting {
                "Starting"
            } else {
                model::confirm_label(preview.operation)
            };
            buttons.push(step(
                "helm-confirm",
                label,
                if deletes {
                    Variant::Destructive
                } else {
                    Variant::Default
                },
                !starting,
                Self::start,
                cx,
            ));
        }
        Shown {
            head,
            body: self.review_body(preview, cx),
            foot_note: confirmable.then(|| note("helm-order", ORDER)),
            buttons,
        }
    }

    pub(super) fn refused_phase(
        &self,
        preview: &HelmOperationPreview,
        message: &str,
        cx: &mut Context<Self>,
    ) -> Shown {
        let mut head = Self::review_head(preview);
        head.push(alert("helm-review-error", message.to_owned()));
        Shown {
            head,
            body: self.review_body(preview, cx),
            foot_note: None,
            buttons: vec![
                step("helm-close", "Close", Variant::Ghost, true, Self::close, cx),
                step(
                    "helm-change",
                    "Change",
                    Variant::Outline,
                    true,
                    Self::change,
                    cx,
                ),
                step(
                    "helm-review-again",
                    "Review again",
                    Variant::Default,
                    true,
                    Self::review,
                    cx,
                ),
            ],
        }
    }

    pub(super) fn lost_phase(&self, lost: &Lost, cx: &mut Context<Self>) -> Shown {
        let mut text = START_LOST.to_owned();
        if let Some(error) = &lost.error {
            text.push(' ');
            text.push_str(error);
        }
        let mut head = Self::review_head(&lost.preview);
        head.push(alert("helm-start-lost", text));
        Shown {
            head,
            body: self.review_body(&lost.preview, cx),
            foot_note: None,
            buttons: vec![
                step(
                    "helm-close",
                    "Close",
                    Variant::Outline,
                    true,
                    Self::close,
                    cx,
                ),
                press(
                    "helm-look-again",
                    "Check again",
                    Variant::Default,
                    28.,
                    true,
                    cx,
                    |this, _, cx| this.look_for_run(cx),
                ),
            ],
        }
    }
}
