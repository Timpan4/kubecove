//! Two entries, or two Helm values files, side by side without a cluster.

use super::super::Inspector;
use super::super::controls::Variant;
use super::super::delivery_ui as dui;
use super::super::surface;
use super::objects_view::{diagnostic, row};
use super::source::origin_link;
use super::toolbar::{action, caution, more, note, region};
use super::{Fetch, Project, text};
use crate::targets::TestSupportExt;
use crate::theme::MONO;
use crate::ui;
use gpui_kit::component::select::Select;
use gpui_kit::{AnyElement, Context, Div, SharedString, div, prelude::*, px};
use kubecove_lib::models::{
    ManifestChange, ManifestCompareSource, ManifestComparison, ManifestFieldChange,
    ManifestObjectChange,
};

impl Inspector {
    /// `None` when the entry has nothing to be compared with.
    pub(super) fn manifest_comparison(
        &self,
        project: &Project,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let inspection = project.inspection.data()?;
        let (left, others) = text::compare_options(inspection)?;
        if others.is_empty() {
            return None;
        }
        let (left, hint) = match &left {
            ManifestCompareSource::Values { path } => (path.clone(), "Choose a values file"),
            ManifestCompareSource::Entry { entry } => {
                let known = inspection.entries.iter().find(|item| item.entry == *entry);
                (
                    known.map(text::entry).unwrap_or_default(),
                    "Choose an entry",
                )
            }
        };
        let chosen = project.pickers.others.read(cx).selected_value().is_some();
        let block = project.busy().or((!chosen).then_some(hint));
        let head = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .child(ui::xs(format!("{left} →")).min_w_0())
            .child(
                div().w(px(288.)).max_w_full().child(
                    Select::new(&project.pickers.others)
                        .id("manifest-compare-with")
                        .accessibility_label("Compare with")
                        .placeholder(hint)
                        .h(px(28.))
                        .text_xs()
                        .w_full(),
                ),
            )
            .child(action(
                "manifest-compare",
                "Compare",
                "Compare",
                Variant::Outline,
                block,
                |this, _, cx| this.compare_manifests(cx),
                cx,
            ));
        let mut children = vec![head.into_any_element()];
        if let Some(comparison) = &project.comparison {
            let read = &comparison.read;
            let loading = self.loading.phase("manifest-comparison", read.loading());
            if let Some(slot) = surface::pending_slot(loading) {
                children.push(slot);
            } else {
                match read {
                    Fetch::Ready(result) if comparison.values => {
                        children.extend(values(project, result, cx));
                    }
                    Fetch::Ready(result) => children.extend(entries(project, result, cx)),
                    Fetch::Failed(error) => {
                        children.push(surface::failed("Could not compare", error.message.clone()))
                    }
                    Fetch::Idle | Fetch::Loading { .. } => {}
                }
            }
        }
        Some(region("manifest-comparison", "Entry comparison", children))
    }
}

const LIST: &str = "comparison";

fn partial(result: &ManifestComparison) -> Option<AnyElement> {
    let reason = result.partial_reason.clone()?;
    Some(caution("manifest-comparison-partial", reason))
}

fn diagnostics(
    project: &Project,
    result: &ManifestComparison,
    cx: &mut Context<Inspector>,
) -> Vec<AnyElement> {
    let shown = result.diagnostics.iter().take(project.limit(LIST));
    shown
        .enumerate()
        .map(|(index, item)| {
            let key = format!("manifest-comparison-diagnostic:{index}");
            diagnostic(project, key, item, cx)
        })
        .collect()
}

fn values(
    project: &Project,
    result: &ManifestComparison,
    cx: &mut Context<Inspector>,
) -> Vec<AnyElement> {
    let limit = project.limit(LIST);
    let mut children: Vec<AnyElement> = partial(result).into_iter().collect();
    let all = &result.values;
    if all.is_empty() {
        let same = if result.partial_reason.is_some() {
            "No difference could be shown."
        } else {
            "Both files have the same values."
        };
        children.push(note("manifest-comparison-summary", same));
    }
    children.extend(
        all.iter()
            .take(limit)
            .enumerate()
            .map(|(index, item)| field(format!("manifest-value:{index}"), item).into_any_element()),
    );
    children.extend(more(
        LIST,
        limit,
        all.len().max(result.diagnostics.len()),
        cx,
    ));
    children.extend(diagnostics(project, result, cx));
    children
}

fn entries(
    project: &Project,
    result: &ManifestComparison,
    cx: &mut Context<Inspector>,
) -> Vec<AnyElement> {
    let limit = project.limit(LIST);
    let mut children: Vec<AnyElement> = partial(result).into_iter().collect();
    let changed: Vec<_> = result
        .objects
        .iter()
        .filter(|item| item.change != ManifestChange::Unchanged)
        .collect();
    for (index, item) in changed.iter().take(limit).enumerate() {
        children.push(object(project, index, item, cx));
    }
    children.extend(more(
        LIST,
        limit,
        changed.len().max(result.diagnostics.len()),
        cx,
    ));
    // Without a complete render on both sides, nothing here proves that they are equal.
    let summary = if changed.is_empty() && result.partial_reason.is_none() {
        "Both entries render the same objects.".to_owned()
    } else {
        let same = result.objects.len() - changed.len();
        format!("{} unchanged.", text::count(same, "object", "objects"))
    };
    children.push(note("manifest-comparison-summary", summary));
    children.extend(diagnostics(project, result, cx));
    children
}

fn object(
    project: &Project,
    index: usize,
    item: &ManifestObjectChange,
    cx: &mut Context<Inspector>,
) -> AnyElement {
    let (tone, change) = text::change(item.change);
    let name = text::object(&item.object);
    let mut origins = Vec::new();
    for side in [&item.left, &item.right].into_iter().flatten() {
        if !origins.contains(&&side.origin) {
            origins.push(&side.origin);
        }
    }
    let links: Vec<_> = origins
        .into_iter()
        .enumerate()
        .map(|(at, origin)| {
            let id = format!("manifest-change-origin:{index}:{at}");
            origin_link(project, id, &origin.path, origin.line, cx)
        })
        .collect();
    div()
        .flex()
        .flex_col()
        .child(
            row()
                .id(SharedString::from(format!("manifest-change:{index}")))
                .test_support()
                .aria_label(format!("{change}: {name}"))
                .child(dui::tinted_badge(tone, change))
                .child(ui::medium(ui::xs(name)).flex_1().min_w(px(192.)))
                .children(links),
        )
        .children(
            item.reason
                .clone()
                .map(|reason| ui::muted(ui::xs(reason)).pl(px(16.))),
        )
        .children(
            item.fields.iter().enumerate().map(|(at, change)| {
                field(format!("manifest-field:{index}:{at}"), change).pl(px(16.))
            }),
        )
        .into_any_element()
}

/// One changed field with its value on both sides.
fn field(id: String, item: &ManifestFieldChange) -> Div {
    let change = text::field_change(item);
    div().child(
        div()
            .id(SharedString::from(id))
            .test_support()
            .aria_label(format!("{}: {change}", item.path))
            .flex()
            .flex_wrap()
            .gap_x(px(8.))
            .py(px(2.))
            .child(
                ui::xs(format!("{}:", item.path))
                    .font_family(MONO)
                    .min_w_0(),
            )
            .child(ui::muted(ui::xs(change)).min_w_0()),
    )
}
