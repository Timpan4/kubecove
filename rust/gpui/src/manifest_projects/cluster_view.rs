//! One rendered object beside the API server's dry run and the live object. Each part says on its
//! own what is missing, and a missing part never reads as "no difference".

use super::super::Inspector;
use super::super::controls::Variant;
use super::super::delivery_ui as dui;
use super::super::surface;
use super::source::{code_block, origin_link};
use super::toolbar::{action, note, region};
use super::{ClusterComparison, Fetch, Project, text};
use crate::targets::TestSupportExt;
use crate::theme::MONO;
use crate::ui;
use gpui_kit::{AnyElement, Context, Div, SharedString, div, prelude::*, px};
use kubecove_lib::models::{ManifestLiveComparison, ManifestPart, ManifestPartField};
use std::sync::Arc;

const NO_REASON: &str = "KubeCove did not get a reason.";

impl Inspector {
    pub(super) fn manifest_cluster_comparison(
        &self,
        project: &Project,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let live = project.live.as_ref()?;
        let title = format!(
            "{} in {}",
            text::object(&live.object),
            self.manifest_projects.context
        );
        let object = live.object.clone();
        let reading = live.read.loading().then_some("The comparison is running.");
        let block = project.busy().or(reading);
        let mut children = vec![
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.))
                .child(
                    ui::medium(ui::xs(title.clone()))
                        .flex_1()
                        .min_w(px(200.))
                        .id("manifest-cluster-title")
                        .test_support()
                        .aria_label(title),
                )
                .child(action(
                    "manifest-cluster-again",
                    "Compare again",
                    "Compare again",
                    Variant::Outline,
                    block,
                    move |this, _, cx| this.compare_manifest_object(object.clone(), cx),
                    cx,
                ))
                .child(action(
                    "manifest-cluster-close",
                    "Close",
                    "Close cluster comparison",
                    Variant::Ghost,
                    None,
                    |this, _, cx| this.close_cluster_comparison(cx),
                    cx,
                ))
                .into_any_element(),
        ];
        let loading = self.loading.phase("manifest-cluster", live.read.loading());
        if let Some(slot) = surface::pending_slot(loading) {
            children.push(slot);
        } else {
            match &live.read {
                Fetch::Ready(result) => children.extend(parts(project, live, result, cx)),
                Fetch::Failed(error) => children.push(surface::failed(
                    "Could not compare with the cluster",
                    error.message.clone(),
                )),
                Fetch::Idle | Fetch::Loading { .. } => {}
            }
        }
        Some(region("manifest-cluster", "Cluster comparison", children))
    }
}

fn parts(
    project: &Project,
    live: &ClusterComparison,
    result: &ManifestLiveComparison,
    cx: &mut Context<Inspector>,
) -> Vec<AnyElement> {
    let [local, admission, current] = &live.yaml;
    let origin = &result.origin;
    let link = origin_link(
        project,
        "manifest-cluster-origin",
        &origin.path,
        origin.line,
        cx,
    );
    let columns = div()
        .flex()
        .flex_wrap()
        .items_start()
        .gap(px(12.))
        .child(part(
            "local",
            "Local",
            "What this project renders.",
            &result.local,
            local.as_ref(),
            Some(link),
        ))
        .child(part(
            "admission",
            "Admission",
            "The API server's answer to a dry run. A later apply can still be refused.",
            &result.admission,
            admission.as_ref(),
            None,
        ))
        .child(part(
            "live",
            "Live",
            "The object in the cluster now.",
            &result.live,
            current.as_ref(),
            None,
        ));
    let mut children = vec![
        columns.into_any_element(),
        note("manifest-cluster-verdict", text::verdict(result)),
    ];
    children.extend(
        result
            .fields
            .iter()
            .enumerate()
            .map(|(index, item)| field(index, item, result)),
    );
    children
}

fn part(
    id: &str,
    title: &'static str,
    about: &'static str,
    part: &ManifestPart,
    yaml: Option<&Arc<[SharedString]>>,
    link: Option<AnyElement>,
) -> Div {
    let (tone, label, state) = text::part(part.state);
    let missing = yaml
        .is_none()
        .then(|| part.reason.clone().unwrap_or_else(|| NO_REASON.to_owned()));
    let panel = ui::panel()
        .id(SharedString::from(format!("manifest-part:{id}:{state}")))
        .test_support()
        .role(gpui_kit::Role::Group)
        .aria_label(title)
        .aria_description(missing.clone().unwrap_or_else(|| label.to_owned()))
        .flex()
        .flex_col()
        .gap(px(6.))
        .p(px(8.))
        .overflow_hidden()
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.))
                .child(ui::semibold(ui::xs(title)))
                .child(dui::tinted_badge(tone, label)),
        );
    let panel = match (missing, yaml) {
        (Some(reason), _) => panel.child(ui::xs(reason)),
        (None, yaml) => panel
            .child(ui::muted(ui::xs(about)))
            .children(link)
            .children(yaml.map(|yaml| {
                code_block(
                    format!("manifest-part-yaml:{id}"),
                    format!("{title} YAML"),
                    yaml,
                )
            })),
    };
    // Three columns share a wide page and stack in a narrow one.
    div().flex_1().min_w(px(240.)).child(panel)
}

fn field(index: usize, item: &ManifestPartField, result: &ManifestLiveComparison) -> AnyElement {
    let local = text::part_value(&result.local, item.local.as_deref());
    let admission = text::part_value(&result.admission, item.admission.as_deref());
    let live = text::part_value(&result.live, item.live.as_deref());
    let value = |title: &'static str, value: &str| {
        div()
            .flex_1()
            .min_w(px(120.))
            .child(ui::muted(ui::xs(title)))
            .child(ui::xs(value.to_owned()).font_family(MONO))
    };
    super::objects_view::row()
        .id(SharedString::from(format!("manifest-part-field:{index}")))
        .test_support()
        .aria_label(item.path.clone())
        .aria_description(format!("Local {local}, admission {admission}, live {live}"))
        .child(
            ui::xs(item.path.clone())
                .font_family(MONO)
                .flex_1()
                .min_w(px(200.)),
        )
        .child(value("Local", local))
        .child(value("Admission", admission))
        .child(value("Live", live))
        .into_any_element()
}
