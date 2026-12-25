//! What an entry renders: its problems at their file and line, and its objects with their origin.

use super::super::Inspector;
use super::super::controls::Variant;
use super::super::delivery_ui as dui;
use super::source::{code_block, origin_link};
use super::toolbar::{action, caution, more, note, region};
use super::{Project, text};
use crate::targets::TestSupportExt;
use crate::theme::Tokens;
use crate::ui;
use gpui_kit::{AnyElement, Context, Div, SharedString, div, prelude::*, px};
use kubecove_lib::models::{
    ManifestDiagnostic, ManifestEntryKind, ManifestProjectInspection, ManifestProjectObject,
};

/// A list row whose controls wrap below its text in a narrow pane.
pub(super) fn row() -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(8.))
        .py(px(6.))
        .border_t_1()
        .border_color(Tokens::border())
}

/// One diagnostic. `key` prefixes its IDs, so two regions can show the same one.
pub(super) fn diagnostic(
    project: &Project,
    key: String,
    item: &ManifestDiagnostic,
    cx: &mut Context<Inspector>,
) -> AnyElement {
    let (tone, severity) = text::severity(item.severity);
    let open = item.origin.as_ref().map(|origin| {
        let id = format!("{key}:open");
        origin_link(project, id, &origin.path, origin.line, cx)
    });
    row()
        .id(SharedString::from(key))
        .test_support()
        .aria_label(text::diagnostic(item))
        .when_some(item.origin.as_ref(), |row, origin| {
            row.aria_description(text::origin(origin))
        })
        .child(dui::tinted_badge(tone, severity))
        .child(
            div()
                .flex_1()
                .min_w(px(240.))
                .child(ui::xs(item.message.clone()))
                .children(item.field_path.clone().map(|path| ui::muted(ui::xs(path)))),
        )
        .children(open)
        .into_any_element()
}

impl Inspector {
    pub(super) fn manifest_diagnostics(
        &self,
        project: &Project,
        all: &[ManifestDiagnostic],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        const LIST: &str = "diagnostics";
        let mut children = Vec::new();
        if all.is_empty() {
            let none = "No problems found in the files.";
            children.push(note("manifest-no-diagnostics", none));
        }
        for (index, item) in all.iter().take(project.limit(LIST)).enumerate() {
            let key = format!("manifest-diagnostic:{}:{index}", text::code(item.code));
            children.push(diagnostic(project, key, item, cx));
        }
        children.extend(more(LIST, project.limit(LIST), all.len(), cx));
        region("manifest-diagnostics", "Project diagnostics", children)
    }

    pub(super) fn manifest_objects(
        &self,
        project: &Project,
        inspection: &ManifestProjectInspection,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        const LIST: &str = "objects";
        let all = &inspection.objects;
        let mut children = vec![note("manifest-offline", text::OFFLINE)];
        if !inspection.complete {
            children.push(caution("manifest-incomplete", text::INCOMPLETE));
        }
        let offline = self
            .manifest_projects
            .context
            .is_empty()
            .then_some(text::NOT_CONNECTED);
        let block = project.busy().or(offline);
        if all.is_empty() {
            let chart = inspection
                .selected
                .as_ref()
                .is_some_and(|entry| entry.kind == ManifestEntryKind::HelmChart);
            let empty = if chart {
                "Chart templates are not rendered here."
            } else {
                "This entry renders no objects."
            };
            children.push(note("manifest-no-objects", empty));
        } else if let Some(block) = block {
            children.push(note(
                "manifest-live-off",
                format!("Compare with cluster is off. {block}"),
            ));
        }
        for (index, item) in all.iter().take(project.limit(LIST)).enumerate() {
            children.push(object(project, index, item, block, cx));
            let Some(lines) = project.yaml.get(&index) else {
                continue;
            };
            children.extend(
                item.redacted
                    .then(|| note(format!("manifest-redacted:{index}"), text::VALUES_HIDDEN)),
            );
            children.push(code_block(
                format!("manifest-yaml-lines:{index}"),
                format!("Rendered YAML of {}", text::object(&item.object)),
                lines,
            ));
        }
        children.extend(more(LIST, project.limit(LIST), all.len(), cx));
        region("manifest-objects", "Rendered objects", children)
    }
}

fn object(
    project: &Project,
    index: usize,
    item: &ManifestProjectObject,
    block: Option<&str>,
    cx: &mut Context<Inspector>,
) -> AnyElement {
    let name = text::object(&item.object);
    let origin = &item.origin;
    let yaml = if project.yaml.contains_key(&index) {
        "Hide YAML"
    } else {
        "Show YAML"
    };
    let target = item.object.clone();
    row()
        .id(SharedString::from(format!("manifest-object:{index}")))
        .test_support()
        .aria_label(name.clone())
        .aria_description(text::origin(origin))
        .child(ui::medium(ui::xs(name.clone())).flex_1().min_w(px(200.)))
        .child(origin_link(
            project,
            format!("manifest-origin:{index}"),
            &origin.path,
            origin.line,
            cx,
        ))
        .child(action(
            format!("manifest-yaml:{index}"),
            yaml,
            format!("{yaml} of {name}"),
            Variant::Ghost,
            None,
            move |this, _, cx| this.toggle_manifest_yaml(index, cx),
            cx,
        ))
        .child(action(
            format!("manifest-live:{}", text::object_id(&item.object)),
            "Compare with cluster",
            format!("Compare with cluster: {name}"),
            Variant::Outline,
            block,
            move |this, _, cx| this.compare_manifest_object(target.clone(), cx),
            cx,
        ))
        .into_any_element()
}
