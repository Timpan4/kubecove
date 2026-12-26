//! The project tree: every file with its edit and its problems, and what was left out.

use super::super::Inspector;
use super::Project;
use super::text::{self, TreeRow};
use super::toolbar::{more, note, region};
use crate::targets::TestSupportExt;
use crate::theme::{Palette, Tokens};
use crate::ui;
use gpui_kit::{AnyElement, Context, SharedString, div, prelude::*, px};
use kubecove_lib::models::{ManifestDiagnosticSeverity, ManifestProjectInspection};
use std::collections::HashMap;

/// Left out files that are named. The rest is counted.
const SKIPPED: usize = 20;
const INDENT: f32 = 12.;

/// How many errors and warnings each file has.
fn problems(inspection: Option<&ManifestProjectInspection>) -> HashMap<&str, usize> {
    let mut counts = HashMap::new();
    for item in inspection.map_or(&[][..], |inspection| &inspection.diagnostics) {
        if item.severity != ManifestDiagnosticSeverity::Info
            && let Some(origin) = &item.origin
        {
            *counts.entry(origin.path.as_str()).or_default() += 1;
        }
    }
    counts
}

impl Inspector {
    pub(super) fn manifest_files(
        &self,
        project: &Project,
        inspection: Option<&ManifestProjectInspection>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        const LIST: &str = "files";
        let files = project.draft.files();
        let rows = text::tree(files);
        let problems = problems(inspection);
        let mut tree = Vec::new();
        for item in rows.iter().take(project.limit(LIST)) {
            tree.push(match *item {
                TreeRow::Directory { path, depth } => directory(path, depth),
                TreeRow::File { index, depth } => {
                    let path = files[index].path.as_str();
                    let count = problems.get(path).copied().unwrap_or_default();
                    file(project, path, depth, count, cx)
                }
            });
        }
        let tree = div().flex().flex_col().children(tree);
        let mut children = vec![tree.into_any_element()];
        children.extend(more(LIST, project.limit(LIST), rows.len(), cx));
        children.extend(skipped(project));
        region("manifest-files", "Project files", children)
    }
}

fn name(path: &str) -> String {
    path.rsplit('/').next().unwrap_or(path).to_owned()
}

fn directory(path: &str, depth: usize) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .py(px(4.))
        .pl(px(depth as f32 * INDENT))
        .child(ui::icon("folder", 14., Tokens::muted_foreground()))
        .child(ui::xs(name(path)).min_w_0().truncate())
        .into_any_element()
}

fn file(
    project: &Project,
    path: &str,
    depth: usize,
    problems: usize,
    cx: &mut Context<Inspector>,
) -> AnyElement {
    let open = project.pane.as_ref().is_some_and(|pane| pane.path == path);
    let changed = project.draft.changed(path).then_some("Changed");
    let problems = (problems > 0).then(|| text::count(problems, "problem", "problems"));
    let about: Vec<&str> = changed.into_iter().chain(problems.as_deref()).collect();
    let about = about.join(", ");
    let target = path.to_owned();
    div()
        .id(SharedString::from(format!("manifest-file:{path}")))
        .test_support()
        .role(gpui_kit::Role::Button)
        .aria_label(path.to_owned())
        .aria_selected(open)
        .when(!about.is_empty(), |row| row.aria_description(about))
        .flex()
        .items_center()
        .gap(px(6.))
        .py(px(4.))
        .pr(px(4.))
        .pl(px(depth as f32 * INDENT))
        .rounded(px(4.))
        .cursor_pointer()
        .when(open, |row| row.bg(Tokens::muted().opacity(0.6)))
        .hover(|row| row.bg(Tokens::muted().opacity(0.4)))
        .focus_visible(|row| row.bg(Tokens::muted().opacity(0.4)))
        .child(ui::icon(
            "file-code-corner",
            14.,
            Tokens::muted_foreground(),
        ))
        .child(ui::xs(name(path)).flex_1().min_w_0().truncate())
        .children(changed.map(|changed| ui::xs(changed).flex_none()))
        .children(problems.map(|problems| {
            ui::xs(problems)
                .flex_none()
                .text_color(Palette::amber500(1.))
        }))
        .on_click(cx.listener(move |this, _, window, cx| {
            this.open_manifest_source(&target, None, false, window, cx);
        }))
        .into_any_element()
}

/// Files that were not read. A preview without them can be wrong, so they are never silent.
fn skipped(project: &Project) -> Vec<AnyElement> {
    let all = &project.skipped;
    if all.is_empty() {
        return Vec::new();
    }
    let count = text::count(all.len(), "file left out", "files left out");
    let mut lines = vec![note("manifest-skipped", count)];
    lines.extend(all.iter().take(SKIPPED).enumerate().map(|(index, file)| {
        note(
            format!("manifest-skipped:{index}"),
            format!("{}: {}", file.path, file.reason),
        )
    }));
    if all.len() > SKIPPED {
        lines.push(note(
            "manifest-skipped-more",
            format!("And {} more.", all.len() - SKIPPED),
        ));
    }
    lines
}
