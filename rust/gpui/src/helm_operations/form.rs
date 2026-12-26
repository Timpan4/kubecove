//! The form of one Helm operation. It only collects input. Rust checks it in the review.

use super::chart::ChartPicker;
use super::model;
use super::parts::{
    alert, checkbox, column, disclosure, field, group, note, radio, step, warning, wrap,
};
use super::task::HelmTask;
use crate::inspector::controls::Variant;
use crate::targets::TestSupportExt;
use crate::theme::{MONO, Tokens};
use crate::ui;
use gpui_kit::component::input::{Editor, EditorState, Input, InputEvent, InputState};
use gpui_kit::{
    AnyElement, App, Context, Div, Entity, KeyDownEvent, Role, SharedString, Subscription, Window,
    div, prelude::*, px,
};
use kubecove_lib::models::{
    HelmOperationIntent, HelmOperationKind, HelmOperationRequest, HelmOperationTarget,
    HelmReleaseRevision, HelmStorageKind, HelmValuesMode,
};

/// What the user can read beside the values editor.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Reference {
    Current,
    Defaults,
}

pub(super) struct Form {
    pub(super) chart: ChartPicker,
    pub(super) release_name: Entity<InputState>,
    pub(super) namespace: Entity<InputState>,
    pub(super) create_namespace: bool,
    pub(super) values: Entity<EditorState>,
    /// What the chart's schema said about the values. Editing them clears it.
    pub(super) values_error: Option<String>,
    pub(super) values_mode: HelmValuesMode,
    pub(super) reference: Option<Reference>,
    pub(super) revision: Option<i32>,
    pub(super) keep_history: bool,
    pub(super) skip_hooks: bool,
}

impl Form {
    pub(super) fn new(window: &mut Window, cx: &mut App) -> Self {
        Self {
            chart: ChartPicker::new(window, cx),
            release_name: cx.new(|cx| InputState::new(window, cx)),
            namespace: cx.new(|cx| InputState::new(window, cx)),
            create_namespace: false,
            values: cx.new(|cx| crate::inspector::yaml::viewer("", window, cx)),
            values_error: None,
            values_mode: HelmValuesMode::default(),
            reference: None,
            revision: None,
            keep_history: false,
            skip_hooks: false,
        }
    }

    /// The buttons depend on what is typed.
    pub(super) fn follow(&self, cx: &mut Context<HelmTask>) -> Vec<Subscription> {
        let mut subscriptions: Vec<_> = [
            &self.release_name,
            &self.namespace,
            &self.chart.name,
            &self.chart.source_name,
            &self.chart.source_url,
        ]
        .into_iter()
        .map(|input| {
            cx.subscribe(input, |_, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            })
        })
        .collect();
        subscriptions.push(
            cx.subscribe(&self.values, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.form.values_error = None;
                    cx.notify();
                }
            }),
        );
        subscriptions
    }
}

/// A DNS label: lowercase letters, digits, and hyphens that are not at an end.
fn is_label(text: &str) -> bool {
    !text.is_empty()
        && !text.starts_with('-')
        && !text.ends_with('-')
        && text
            .chars()
            .all(|own| own == '-' || own.is_ascii_lowercase() || own.is_ascii_digit())
}

impl HelmTask {
    /// What the form asks for, or what it still needs.
    pub(super) fn request(&self, cx: &App) -> Result<HelmOperationRequest, &'static str> {
        let form = &self.form;
        let text = |input: &Entity<InputState>| input.read(cx).value().trim().to_owned();
        let digest = || {
            if form.chart.fetch.loading() {
                return Err("Wait until the chart is fetched.");
            }
            match &form.chart.held {
                Some(chart) => Ok(chart.digest.clone()),
                None => Err("Fetch a chart or choose a chart file first."),
            }
        };
        let values_yaml = || form.values.read(cx).value().to_string();
        let expected = || {
            self.release
                .as_ref()
                .and_then(|release| release.state.current_revision)
                .ok_or("This release has no current revision.")
        };
        let intent = match self.kind {
            HelmOperationKind::Install => HelmOperationIntent::Install {
                chart_digest: digest()?,
                values_yaml: values_yaml(),
                create_namespace: form.create_namespace,
            },
            HelmOperationKind::Upgrade => HelmOperationIntent::Upgrade {
                chart_digest: digest()?,
                values_yaml: values_yaml(),
                values_mode: form.values_mode,
                expected_revision: expected()?,
            },
            HelmOperationKind::Rollback => HelmOperationIntent::Rollback {
                to_revision: form.revision.ok_or("Choose a revision first.")?,
                expected_revision: expected()?,
            },
            HelmOperationKind::Uninstall => HelmOperationIntent::Uninstall {
                expected_revision: expected()?,
                keep_history: form.keep_history,
            },
        };
        let (target, storage_kind) = match &self.release {
            Some(release) => (release.state.target.clone(), release.storage_kind),
            None => {
                let target = HelmOperationTarget {
                    cluster_context: self.context.clone(),
                    namespace: text(&form.namespace),
                    name: text(&form.release_name),
                };
                if target.name.is_empty() || target.namespace.is_empty() {
                    return Err("Enter a release name and a namespace.");
                }
                if target.name.len() > 53 || !target.name.split('.').all(is_label) {
                    return Err(
                        "A release name has at most 53 lowercase letters, digits, hyphens and dots.",
                    );
                }
                if target.namespace.len() > 63 || !is_label(&target.namespace) {
                    return Err(
                        "A namespace has at most 63 lowercase letters, digits and hyphens.",
                    );
                }
                (target, HelmStorageKind::default())
            }
        };
        Ok(HelmOperationRequest {
            target,
            storage_kind,
            intent,
            skip_hooks: form.skip_hooks,
            kubeconfig_env_var: None,
        })
    }

    pub(super) fn form_body(&self, cx: &mut Context<Self>) -> Div {
        let form = &self.form;
        let mut body = column(16.);
        if let Some(release) = &self.release {
            body = body.children(super::release::owners(
                &release.state.owners,
                release.state.owners_gap.as_deref(),
                "helm-form",
            ));
        }
        if self.takes_chart() {
            body = body.child(self.chart_fields(cx));
        }
        match self.kind {
            HelmOperationKind::Install => {
                body = body.child(self.install_target(cx)).child(self.values(cx));
            }
            HelmOperationKind::Upgrade => body = body.child(self.values(cx)),
            HelmOperationKind::Rollback => body = body.child(self.revisions(cx)),
            HelmOperationKind::Uninstall => {
                body = body.child(checkbox(
                    "helm-keep-history",
                    "Keep release history",
                    "The objects are deleted. The stored revisions stay in the cluster.",
                    form.keep_history,
                    cx,
                    |this| this.form.keep_history = !this.form.keep_history,
                ));
            }
        }
        body.child(checkbox(
            "helm-skip-hooks",
            "Skip hooks",
            "Runs none of the chart's hooks. The release can need what they do.",
            form.skip_hooks,
            cx,
            |this| this.form.skip_hooks = !this.form.skip_hooks,
        ))
    }

    pub(super) fn form_foot(
        &self,
        cx: &mut Context<Self>,
    ) -> (Option<AnyElement>, Vec<AnyElement>) {
        let missing = self.request(cx).err();
        let buttons = vec![
            step(
                "helm-cancel",
                "Cancel",
                Variant::Outline,
                true,
                Self::close,
                cx,
            ),
            step(
                "helm-review-button",
                format!("Review {}", model::noun(self.kind)),
                Variant::Default,
                missing.is_none(),
                Self::review,
                cx,
            ),
        ];
        (
            missing.map(|reason| note("helm-form-missing", reason)),
            buttons,
        )
    }

    fn install_target(&self, cx: &mut Context<Self>) -> AnyElement {
        let input = |state: &Entity<InputState>, id: &'static str, label: &'static str| {
            field(label, Input::new(state).id(id).aria_label(label))
                .flex_1()
                .min_w(px(200.))
        };
        column(8.)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(12.))
                    .child(input(
                        &self.form.release_name,
                        "helm-release-name",
                        "Release name",
                    ))
                    .child(input(&self.form.namespace, "helm-namespace", "Namespace")),
            )
            .child(checkbox(
                "helm-create-namespace",
                "Create the namespace",
                "Only when it does not exist.",
                self.form.create_namespace,
                cx,
                |this| this.form.create_namespace = !this.form.create_namespace,
            ))
            .into_any_element()
    }

    fn revisions(&self, cx: &mut Context<Self>) -> AnyElement {
        let state = self.release.as_ref().map(|release| &release.state);
        let current = state.and_then(|state| state.current_revision);
        let revisions = state.map_or(&[][..], |state| &state.revisions);
        let rows: Vec<AnyElement> = revisions
            .iter()
            .filter(|revision| Some(revision.revision) != current)
            .map(|revision| {
                let number = revision.revision;
                let id = format!("helm-revision:{number}");
                let label = format!("Revision {number}");
                match &revision.rollback_blocked_reason {
                    Some(reason) => note(id, format!("{label}: {reason}")),
                    None => radio(
                        id,
                        label,
                        Some(self.revision_detail(revision)),
                        self.form.revision == Some(number),
                        cx,
                        move |this, _, cx| {
                            this.form.revision = Some(number);
                            cx.notify();
                        },
                    ),
                }
            })
            .collect();
        column(6.)
            .child(ui::medium(ui::xs("Roll back to")))
            .child(
                column(6.)
                    .children(rows)
                    .id("helm-revisions")
                    .test_support()
                    .role(Role::RadioGroup)
                    .aria_label("Roll back to"),
            )
            .into_any_element()
    }

    fn revision_detail(&self, revision: &HelmReleaseRevision) -> String {
        let chart = revision
            .chart
            .as_ref()
            .map(|chart| format!("{} {}", chart.name, chart.version));
        let updated = revision
            .updated_at
            .as_deref()
            .and_then(|value| crate::model::exact_timestamp(value, self.timezone));
        [
            Some(model::condition(revision.status).to_owned()),
            chart,
            updated,
            revision.description.clone(),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" \u{b7} ")
    }

    fn values(&self, cx: &mut Context<Self>) -> AnyElement {
        let form = &self.form;
        let mut block = column(8.);
        if self.kind == HelmOperationKind::Upgrade {
            block = block.child(checkbox(
                "helm-keep-values",
                "Keep current values",
                "The values below change or add to them. Without this, they are dropped.",
                form.values_mode == HelmValuesMode::Merge,
                cx,
                |this| {
                    this.form.values_mode = match this.form.values_mode {
                        HelmValuesMode::Merge => HelmValuesMode::Replace,
                        HelmValuesMode::Replace => HelmValuesMode::Merge,
                    };
                },
            ));
        }
        let border = if form.values_error.is_some() {
            Tokens::destructive()
        } else {
            Tokens::border()
        };
        let editor = div()
            .id("helm-values")
            .test_support()
            // Tab indents in the editor, so Escape is the keyboard's way out.
            .on_key_down(|event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    window.focus_next(cx);
                    cx.stop_propagation();
                }
            })
            .relative()
            .flex()
            .flex_col()
            .h(px(220.))
            .rounded(px(8.))
            .border_1()
            .border_color(border)
            .overflow_hidden()
            .child(Editor::new(&form.values).aria_label("Values").size_full());
        block = block
            .child(field("Values", editor))
            .children(
                form.values_error
                    .clone()
                    .map(|error| alert("helm-values-error", error)),
            )
            .child(note(
                "helm-values-note",
                "YAML. Press Escape to leave the editor.",
            ));
        block.children(self.references(cx)).into_any_element()
    }

    /// The values the release has and the defaults of the chosen chart, each behind a button.
    fn references(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let form = &self.form;
        let mut shown = Vec::new();
        let current = self.release.as_ref().map(|release| &release.state.values);
        if let Some(values) = current.filter(|_| self.kind == HelmOperationKind::Upgrade) {
            let open = form.reference == Some(Reference::Current);
            shown.push(reference_button(
                Reference::Current,
                format!("Current values ({})", values.len()),
                open,
                cx,
            ));
            if open {
                let lines: Vec<String> = values
                    .iter()
                    .map(|value| match (&value.value, value.redacted) {
                        (Some(text), false) => format!("{}: {text}", value.path),
                        _ => format!("{}: Value hidden", value.path),
                    })
                    .collect();
                shown.push(reference_text(
                    "helm-current-values",
                    "Current values",
                    lines,
                ));
            }
        }
        if let Some(chart) = &form.chart.held {
            let open = form.reference == Some(Reference::Defaults);
            shown.push(reference_button(
                Reference::Defaults,
                "Chart defaults".into(),
                open,
                cx,
            ));
            if open {
                let lines = chart.default_values_yaml.lines().map(str::to_owned);
                shown.push(reference_text(
                    "helm-default-values",
                    "Chart defaults",
                    lines.collect(),
                ));
            }
        }
        shown
    }

    /// The source form, with write-only credentials.
    pub(super) fn source_form(&self, cx: &mut Context<Self>) -> AnyElement {
        let picker = &self.form.chart;
        let input = |state: &Entity<InputState>, id: &'static str, label: &'static str| {
            field(label, Input::new(state).id(id).aria_label(label))
                .flex_1()
                .min_w(px(200.))
        };
        let pair = |a: Div, b: Div| div().flex().flex_wrap().gap(px(12.)).child(a).child(b);
        let mut body = vec![
            pair(
                input(&picker.source_name, "helm-source-name", "Source name"),
                input(&picker.source_url, "helm-source-url", "Source address"),
            )
            .into_any_element(),
            pair(
                input(
                    &picker.username,
                    "helm-source-username",
                    "Username (optional)",
                ),
                input(
                    &picker.password,
                    "helm-source-password",
                    "Password or token (optional)",
                ),
            )
            .into_any_element(),
            note(
                "helm-source-note",
                "Kept until this session ends and sent only to this source. The form is cleared when you approve.",
            ),
        ];
        body.extend(
            picker
                .approval
                .failure()
                .map(|error| alert("helm-source-error", error.to_owned())),
        );
        let label = if picker.approval.loading() {
            "Approving source"
        } else {
            "Approve source"
        };
        body.push(
            wrap(vec![
                super::parts::press(
                    "helm-source-approve",
                    label,
                    Variant::Default,
                    28.,
                    picker.approvable(cx),
                    cx,
                    Self::approve_source,
                ),
                super::parts::press(
                    "helm-source-cancel",
                    "Cancel",
                    Variant::Outline,
                    28.,
                    !picker.approval.loading(),
                    cx,
                    |this, window, cx| {
                        this.focus.focus(window, cx);
                        this.toggle_source_form(window, cx);
                    },
                ),
            ])
            .into_any_element(),
        );
        group("helm-source-form", "Add chart source", &[], body)
    }

    pub(super) fn form_error(&self) -> Option<AnyElement> {
        match &self.phase {
            super::task::Phase::Form { error: Some(error) } => {
                Some(alert("helm-form-error", error.clone()))
            }
            _ => None,
        }
    }

    pub(super) fn remark_line(&self) -> Option<AnyElement> {
        self.remark.map(|remark| warning("helm-remark", remark))
    }
}

fn reference_button(
    reference: Reference,
    label: String,
    open: bool,
    cx: &mut Context<HelmTask>,
) -> AnyElement {
    let id = match reference {
        Reference::Current => "helm-show-current",
        Reference::Defaults => "helm-show-defaults",
    };
    disclosure(id, label.clone(), label, open, cx, move |this, _, cx| {
        this.form.reference = (!open).then_some(reference);
        cx.notify();
    })
}

fn reference_text(id: &'static str, label: &'static str, lines: Vec<String>) -> AnyElement {
    let text: SharedString = lines.join("\n").into();
    ui::panel()
        .id(id)
        .test_support()
        .role(Role::Group)
        .aria_label(label)
        .aria_description(text.clone())
        .max_h(px(220.))
        .overflow_scroll()
        .p(px(10.))
        .font_family(MONO)
        .text_size(px(12.))
        .line_height(px(18.))
        .whitespace_nowrap()
        .child(text)
        .into_any_element()
}
