//! The preview of a draft. Everything that is not known has its own place, so an incomplete render
//! never looks like the exact change. `DefinitionPreviewView.svelte`.

use super::draft::ReadyPreview;
use super::model::{self, Difference, Section, Shown};
use super::parts::{column, frame, group, issue_color, item, line, note, row};
use crate::inspector::controls::diff_pre;
use crate::targets::TestSupportExt;
use crate::theme::{MONO, Palette, Tokens};
use crate::ui::{self, Tone};
use gpui_kit::{AnyElement, Role, SharedString, div, prelude::*, px};
use kubecove_lib::models::DefinitionPreview;

const NOT_EXACT: &str =
    "Some inputs of this object were not compared, so this is not the exact change.";

fn section(section: Section) -> Option<AnyElement> {
    if section.lines.is_empty() {
        return None;
    }
    let title = section.title;
    let lines = section.lines.into_iter().enumerate().map(|(index, text)| {
        item(
            format!("definition-line:{title}:{index}"),
            text.clone(),
            ui::xs(text),
        )
    });
    let body = frame(section.warning)
        .child(ui::semibold(ui::xs(title)))
        .child(column(4.).children(lines))
        .children(section.note.map(|text| warning_note(title, text)));
    Some(group(format!("definition-section:{title}"), title, body))
}

fn warning_note(title: &str, text: impl Into<SharedString>) -> AnyElement {
    line(
        format!("definition-note:{title}"),
        text,
        Palette::amber300(),
        Role::Note,
    )
}

fn validation(preview: &DefinitionPreview) -> Option<AnyElement> {
    let lines = preview.issues.iter().enumerate().map(|(index, issue)| {
        let error = model::is_error(issue);
        let severity = if error { "Error" } else { "Warning" };
        let text = format!("{severity}: {}", issue.message);
        item(
            format!("definition-line:Validation:{index}"),
            text.clone(),
            ui::xs(text).text_color(issue_color(error)),
        )
    });
    let body = frame(false)
        .child(ui::semibold(ui::xs("Validation")))
        .child(column(4.).children(lines));
    (!preview.issues.is_empty()).then(|| group("definition-section:Validation", "Validation", body))
}

fn affected(preview: &DefinitionPreview, hint: Option<&str>) -> Option<AnyElement> {
    const TITLE: &str = "Affected objects";
    let note = model::target_note(preview, hint).map(|text| warning_note(TITLE, text));
    if preview.targets.is_empty() {
        return note;
    }
    let rows = preview.targets.iter().enumerate().map(|(index, target)| {
        let (tone, effect) = model::effect(target.effect);
        let title = model::object_title(&target.object);
        let detail = model::target_detail(target);
        item(
            format!("definition-line:{TITLE}:{index}"),
            format!("{effect}: {title}{detail}"),
            div()
                .flex()
                .items_start()
                .gap(px(8.))
                .child(ui::status_badge(tone, effect))
                .child(
                    column(0.)
                        .flex_1()
                        .pt(px(2.))
                        .child(ui::medium(ui::xs(title)))
                        .when(!detail.is_empty(), |text| {
                            let detail = detail.trim_start_matches([',', ' ', '·']).to_owned();
                            text.child(ui::muted(ui::xs(detail)))
                        }),
                ),
        )
    });
    let body = frame(false)
        .child(ui::semibold(ui::xs(TITLE)))
        .child(column(6.).children(rows))
        .children(note);
    Some(group(format!("definition-section:{TITLE}"), TITLE, body))
}

/// Both ways of retiring next to each other, or below each other when the dialog is narrow.
fn outcomes(preview: &DefinitionPreview) -> Option<AnyElement> {
    let retirement = preview.retirement.as_ref()?;
    let ways = retirement.outcomes.iter().filter_map(|outcome| {
        let chosen = outcome.mode == retirement.mode;
        let shown = section(model::outcome(outcome))?;
        Some(
            div()
                .flex_1()
                .min_w(px(260.))
                .rounded(px(9.))
                .border_1()
                .border_color(if chosen {
                    Tokens::primary().opacity(0.6)
                } else {
                    gpui_kit::transparent_black()
                })
                .child(shown),
        )
    });
    Some(
        div()
            .flex()
            .flex_wrap()
            .gap(px(12.))
            .children(ways)
            .into_any_element(),
    )
}

/// One difference with where it comes from. A withheld one has its reason in place of the patch.
fn difference(index: usize, difference: &Difference) -> AnyElement {
    let (basis, meaning) = model::basis(difference.basis);
    let id = |part: &str| format!("definition-difference-{part}:{index}");
    let body = frame(false)
        .child(
            row(8.)
                .child(
                    ui::medium(ui::xs(difference.title.clone()))
                        .flex_1()
                        .min_w_0(),
                )
                .child(
                    ui::outline_badge(basis)
                        .id(SharedString::from(id("basis")))
                        .test_support()
                        .aria_label(basis),
                ),
        )
        .child(ui::muted(ui::xs(meaning)));
    let body = match &difference.shown {
        Shown::Withheld(reason) => body.child(line(
            id("withheld"),
            reason.clone(),
            Palette::amber300(),
            Role::Note,
        )),
        Shown::Same => body.child(note(id("same"), "Both sides are the same.")),
        Shown::Patch(lines) => {
            let text = lines
                .iter()
                .map(|line| line.text.as_str())
                .collect::<Vec<_>>()
                .join("\n");
            body.when(difference.incomplete, |body| {
                body.child(line(
                    id("incomplete"),
                    NOT_EXACT,
                    Palette::amber300(),
                    Role::Note,
                ))
            })
            .child(
                ui::panel()
                    .overflow_hidden()
                    .id(SharedString::from(id("patch")))
                    .test_support()
                    .role(Role::Group)
                    .aria_label(format!("Diff of {}", difference.title))
                    .aria_description(text)
                    .child(diff_pre(id("lines"), lines)),
            )
        }
    };
    group(
        format!("definition-difference:{index}"),
        &format!("Difference for {}", difference.title),
        body,
    )
}

pub(super) fn preview_view(preview: &ReadyPreview, server_hint: Option<&str>) -> AnyElement {
    let answer = &preview.answer;
    let (tone, status, meaning) = if model::is_partial(answer) {
        (
            Tone::Warning,
            "Partial preview",
            "Some of the effect is not known. Read what was not compared.",
        )
    } else {
        (Tone::Success, "Complete preview", "Nothing was changed.")
    };
    let context = format!("Context: {}", answer.cluster_context);
    let head = row(8.)
        .child(
            ui::status_badge(tone, status)
                .id("definition-preview-status")
                .test_support()
                .role(Role::Status)
                .aria_label(status),
        )
        .child(
            ui::xs(context.clone())
                .font_family(MONO)
                .id("definition-preview-context")
                .test_support()
                .aria_label(context),
        )
        .child(ui::muted(ui::xs(meaning)));
    column(12.)
        .pt(px(16.))
        .border_t_1()
        .border_color(Tokens::border())
        .id("definition-preview")
        .test_support()
        .role(Role::Region)
        .aria_label("Preview")
        .child(head)
        .children(validation(answer))
        .children(model::leading(answer).into_iter().filter_map(section))
        .children(affected(answer, server_hint))
        .children(outcomes(answer))
        .children(model::trailing(answer).into_iter().filter_map(section))
        .when(!preview.differences.is_empty(), |view| {
            view.child(ui::semibold(ui::xs("Differences")))
        })
        .children(
            preview
                .differences
                .iter()
                .enumerate()
                .map(|(index, shown)| difference(index, shown)),
        )
        .into_any_element()
}
