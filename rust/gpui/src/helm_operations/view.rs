//! The frame around every phase of a Helm operation: context and effect first, then what changes, and
//! the one button for the next step at the end.

use super::model;
use super::parts::{column, disclosure, group, list, loading, note, row, step};
use super::task::{HelmTask, Phase};
use crate::focus_reveal::RevealFocusExt as _;
use crate::inspector::controls::{Variant, diff_pre};
use crate::targets::TestSupportExt;
use crate::theme::Tokens;
use crate::ui::{self, Tone};
use gpui_kit::{AnyElement, Context, Div, Role, SharedString, Window, div, prelude::*, px};

/// Before the ID of a hook where objects have IDs too.
pub(super) const HOOK: &str = "hook:";

/// How a list names an item, and the state it shows beside the name.
type About<T> = (fn(&T) -> String, fn(&T) -> (Tone, &'static str));

/// What a phase shows: lines that stay in view, the scrolling part, and the next steps.
pub(super) struct Shown {
    pub(super) head: Vec<AnyElement>,
    pub(super) body: Div,
    pub(super) foot_note: Option<AnyElement>,
    pub(super) buttons: Vec<AnyElement>,
}

/// A line that is its own accessible name.
pub(super) fn plain(id: &'static str, text: String) -> AnyElement {
    ui::xs(text.clone())
        .id(id)
        .test_support()
        .aria_label(text)
        .into_any_element()
}

/// Lines of one kind, or the sentence that says why there are none.
pub(super) fn lines_section(
    title: &'static str,
    lines: Vec<String>,
    none: &'static str,
    mut notes: Vec<AnyElement>,
) -> AnyElement {
    let id = format!("helm-section:{title}");
    if lines.is_empty() {
        notes.push(note(format!("{id}:none"), none));
        return group(id, title, &[none.to_owned()], notes);
    }
    let rows = lines
        .iter()
        .enumerate()
        .map(|(index, line)| {
            ui::xs(line.clone())
                .p(px(8.))
                .when(index > 0, |row| {
                    row.border_t_1().border_color(Tokens::border())
                })
                .into_any_element()
        })
        .collect();
    notes.push(list(rows));
    group(id, title, &lines, notes)
}

pub(super) fn labeled_state(title: &str, state: &str) -> String {
    format!("{title}: {state}")
}

impl HelmTask {
    fn toggle_diff(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.diffs.remove(id).is_none()
            && let Some(preview) = self.preview().cloned()
        {
            let item = preview.items.iter().find(|item| item.id == id);
            // A hook and an object can have the same ID.
            let hook = id.strip_prefix(HOOK);
            let hook = preview
                .hooks
                .iter()
                .find(|own| Some(own.id.as_str()) == hook);
            let sides = item
                .and_then(model::item_diff)
                .or_else(|| hook.map(|hook| ("", hook.manifest_yaml.as_str())));
            if let Some((before, after)) = sides {
                let lines = crate::unified_diff::compact(before, after).into();
                self.diffs.insert(id.to_owned(), lines);
            }
        }
        cx.notify();
    }

    /// The button that opens a manifest or its changes, and the lines when they are open.
    pub(super) fn diff(
        &self,
        id: &str,
        label: &'static str,
        title: &str,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let open = self.diffs.get(id);
        let target = id.to_owned();
        let mut shown = vec![disclosure(
            format!("helm-diff-toggle:{id}"),
            label,
            format!("{label} of {title}"),
            open.is_some(),
            cx,
            move |this, _, cx| this.toggle_diff(&target, cx),
        )];
        if let Some(lines) = open {
            let text: Vec<&str> = lines.iter().map(|line| line.text.as_ref()).collect();
            shown.push(
                ui::panel()
                    .overflow_hidden()
                    .id(SharedString::from(format!("helm-diff:{id}")))
                    .test_support()
                    .role(Role::Group)
                    .aria_label(format!("{label} of {title}"))
                    .aria_description(text.join("\n"))
                    .child(diff_pre(format!("helm-diff-lines:{id}"), lines))
                    .into_any_element(),
            );
        }
        shown
    }

    /// Objects in the order of the run. A long list folds the ones that do not change.
    pub(super) fn objects<T>(
        &self,
        items: &[T],
        about: About<T>,
        unchanged: fn(&T) -> bool,
        body: impl Fn(&T, &mut Context<Self>) -> (String, Vec<AnyElement>),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (title_of, state_of) = about;
        let (shown, folded) = model::rows(items, self.unfolded, unchanged);
        let lines: Vec<String> = shown
            .iter()
            .map(|(_, item)| labeled_state(&title_of(item), state_of(item).1))
            .collect();
        let rows = shown
            .iter()
            .enumerate()
            .map(|(index, (place, item))| {
                let (id, body) = body(item, cx);
                row(
                    index == 0,
                    Some(*place),
                    format!("helm-item:{id}").into(),
                    title_of(item),
                    Some(state_of(item)),
                    body,
                )
            })
            .collect::<Vec<_>>();
        let mut parts = vec![note(
            "helm-objects-count",
            model::counts(items.iter().map(|item| state_of(item).1)),
        )];
        if !rows.is_empty() {
            parts.push(list(rows));
        }
        if folded > 0 {
            let label = model::folded_label(folded, self.unfolded);
            parts.push(disclosure(
                "helm-unchanged",
                label.clone(),
                label,
                self.unfolded,
                cx,
                |this, _, cx| {
                    this.unfolded = !this.unfolded;
                    cx.notify();
                },
            ));
        }
        group("helm-section:Objects", "Objects", &lines, parts)
    }

    fn phase_parts(&self, cx: &mut Context<Self>) -> Shown {
        match &self.phase {
            Phase::Form { .. } => {
                let (foot_note, buttons) = self.form_foot(cx);
                let mut head = Vec::new();
                if self.release.is_some() {
                    let context = format!("Context: {}", self.context);
                    head.push(plain("helm-form-context", context));
                }
                head.extend(self.form_error());
                Shown {
                    head,
                    body: self.form_body(cx),
                    foot_note,
                    buttons,
                }
            }
            Phase::Checking { .. } => Shown {
                head: Vec::new(),
                body: column(0.).child(loading(
                    "helm-checking",
                    "Checking every object with the API server. Nothing changes.",
                )),
                foot_note: None,
                buttons: vec![step(
                    "helm-change",
                    "Cancel",
                    Variant::Outline,
                    true,
                    Self::change,
                    cx,
                )],
            },
            Phase::Review { preview, error } => {
                self.review_phase(preview, error.as_deref(), false, cx)
            }
            Phase::Refused { preview, message } => self.refused_phase(preview, message, cx),
            Phase::Starting { preview, .. } => self.review_phase(preview, None, true, cx),
            Phase::Lost(lost) if !lost.looked => self.review_phase(&lost.preview, None, true, cx),
            Phase::Lost(lost) => self.lost_phase(lost, cx),
            Phase::Run(following) => self.run_phase(following, cx),
        }
    }
}

impl Render for HelmTask {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = self.phase_parts(cx);
        let title = self.title();
        // The page already has the form's title.
        let titled = !(self.embedded && matches!(self.phase, Phase::Form { .. }));
        let head = column(6.)
            .flex_none()
            .when(titled, |head| {
                head.child(
                    ui::heading(title.clone(), 14., 20.)
                        .id("helm-title")
                        .test_support()
                        .aria_label(title.clone()),
                )
            })
            .children(self.remark_line())
            .children(shown.head);
        let foot = column(10.)
            .flex_none()
            .pt(px(12.))
            .border_t_1()
            .border_color(Tokens::border())
            .children(shown.foot_note)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_end()
                    .gap(px(8.))
                    .children(shown.buttons),
            );
        let body = if self.embedded {
            shown.body.into_any_element()
        } else {
            div()
                .id("helm-scroll")
                .test_support()
                .flex()
                .flex_col()
                .flex_auto()
                .min_h_0()
                .overflow_y_scroll()
                .child(shown.body.flex_none())
                .reveal_focus_in(&self.scroll)
                .into_any_element()
        };
        column(12.)
            .when(!self.embedded, |view| view.flex_auto().min_h_0())
            .font_family(crate::theme::SANS)
            .text_color(Tokens::foreground())
            .child(head)
            .child(body)
            .child(foot)
            .id("helm-view")
            .test_support()
            .track_focus(&self.focus)
            .aria_label(title)
    }
}
