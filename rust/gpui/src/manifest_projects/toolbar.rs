//! The page around the results: the empty state, the pickers, the review button and what the last
//! read of the files found. Also the pieces every region of the page shares.

use super::super::Inspector;
use super::super::controls::{Variant, button};
use super::super::friendly_error::Operation;
use super::super::{delivery_ui as dui, surface};
use super::{Notice, Project, text};
use crate::backend::ManifestPick;
use crate::targets::TestSupportExt;
use crate::theme::Palette;
use crate::ui;
use gpui_kit::base::A11yDisabledExt;
use gpui_kit::component::input::Input;
use gpui_kit::component::select::Select;
use gpui_kit::{AnyElement, Context, Div, SharedString, Window, div, prelude::*, px};

const ABOUT: &str = "Preview local manifests, Kustomize overlays and chart values before a cluster sees them. The files go only to your KubeCove backend.";

/// A labelled button. A disabled one says why in `reason`.
pub(super) fn action(
    id: impl Into<SharedString>,
    label: &'static str,
    name: impl Into<SharedString>,
    variant: Variant,
    disabled: Option<&str>,
    act: impl Fn(&mut Inspector, &mut Window, &mut Context<Inspector>) + 'static,
    cx: &mut Context<Inspector>,
) -> AnyElement {
    let off = disabled.is_some();
    let (id, name): (SharedString, SharedString) = (id.into(), name.into());
    button(variant, 24., off)
        .id(id)
        .test_support()
        .role(gpui_kit::Role::Button)
        .aria_label(name)
        .when_some(disabled.map(str::to_owned), |button, reason| {
            button.aria_description(reason)
        })
        .child(label)
        .when(!off, |button| {
            button.on_click(cx.listener(move |this, _, window, cx| act(this, window, cx)))
        })
        .a11y_disabled(off)
        .into_any_element()
}

/// A titled part of the page.
pub(super) fn region(
    id: &'static str,
    title: &'static str,
    children: Vec<AnyElement>,
) -> AnyElement {
    ui::card()
        .id(id)
        .test_support()
        .role(gpui_kit::Role::Region)
        .aria_label(title)
        .w_full()
        .gap(px(8.))
        .p(px(12.))
        .child(ui::semibold(ui::sm(title)))
        .children(children)
        .into_any_element()
}

/// A line with its own accessible text.
pub(super) fn note(id: impl Into<SharedString>, text: impl Into<SharedString>) -> AnyElement {
    let (id, text): (SharedString, SharedString) = (id.into(), text.into());
    ui::muted(ui::xs(text.clone()))
        .w_full()
        .min_w_0()
        .id(id)
        .test_support()
        .aria_label(text)
        .into_any_element()
}

/// A line that needs attention before the user goes on.
pub(super) fn caution(id: &'static str, text: impl Into<SharedString>) -> AnyElement {
    let text: SharedString = text.into();
    ui::xs(text.clone())
        .w_full()
        .min_w_0()
        .p(px(12.))
        .rounded(px(8.))
        .border_1()
        .border_color(Palette::amber500(0.35))
        .bg(Palette::amber500(0.05))
        .id(id)
        .test_support()
        .role(gpui_kit::Role::Status)
        .aria_label(text)
        .into_any_element()
}

/// "Show more" below a list that shows `shown` of `total` rows.
pub(super) fn more(
    list: &'static str,
    shown: usize,
    total: usize,
    cx: &mut Context<Inspector>,
) -> Option<AnyElement> {
    (shown < total).then(|| {
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(ui::muted(ui::xs(format!("{shown} of {total}"))))
            .child(action(
                format!("manifest-more:{list}"),
                "Show more",
                "Show more",
                Variant::Ghost,
                None,
                move |this, _, cx| this.show_more_manifests(list, cx),
                cx,
            ))
            .into_any_element()
    })
}

impl Inspector {
    pub(super) fn manifest_header_actions(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(project) = &self.manifest_projects.project else {
            return Vec::new();
        };
        let files = text::count(project.draft.files().len(), "file", "files");
        let label = format!("{}, {files}", project.label);
        let busy = project.reload.as_ref().map(|_| "Reading the files.");
        vec![
            ui::truncated_outline_badge(label.clone(), px(240.))
                .id("manifest-project")
                .test_support()
                .aria_label(label)
                .into_any_element(),
            action(
                "manifests-reload",
                "Reload files",
                "Reload files",
                Variant::Outline,
                busy,
                |this, window, cx| this.reload_manifests(window, cx),
                cx,
            ),
            action(
                "manifests-close",
                "Close project",
                "Close project",
                Variant::Ghost,
                None,
                |this, _, cx| this.close_manifest_project(false, cx),
                cx,
            ),
        ]
    }

    pub(super) fn manifest_projects_body(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Some(project) = &mut self.manifest_projects.project {
            project.sync_pickers(window, cx);
            project.sync_pane(window, cx);
        }
        let error =
            self.manifest_projects.error.as_ref().map(|error| {
                surface::failed("The files could not be opened", error.message.clone())
            });
        let body = div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .w_full()
            .children(error);
        match &self.manifest_projects.project {
            None => body.child(self.no_manifests(cx)),
            Some(project) => self.open_manifests(body, project, cx),
        }
        .into_any_element()
    }

    fn no_manifests(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let busy = self
            .manifest_projects
            .opening
            .as_ref()
            .map(|_| "Waiting for the file dialog.");
        let buttons = div()
            .flex()
            .flex_wrap()
            .justify_center()
            .gap(px(8.))
            .child(action(
                "manifests-open-folder",
                "Open folder",
                "Open folder",
                Variant::Default,
                busy,
                |this, window, cx| this.pick_manifests(ManifestPick::Folder, window, cx),
                cx,
            ))
            .child(action(
                "manifests-open-files",
                "Open files",
                "Open files",
                Variant::Outline,
                busy,
                |this, window, cx| this.pick_manifests(ManifestPick::Files, window, cx),
                cx,
            ));
        dui::empty(
            "manifests-empty",
            "Open a manifest project",
            ABOUT,
            Some(buttons.into_any_element()),
        )
    }

    fn open_manifests(&self, body: Div, project: &Project, cx: &mut Context<Self>) -> Div {
        let inspection = project.inspection.data();
        let phase = self
            .loading
            .phase("surface-manifests", project.inspection.pending());
        let mut results = Vec::new();
        results.extend(self.manifest_source(project, inspection, cx));
        if let Some(slot) = surface::pending_slot(phase) {
            results.push(slot);
        } else if let Some(error) = project.inspection.failure() {
            results.push(self.page_read_failure(
                "Could not preview this project",
                error,
                Operation::Surface,
                cx,
            ));
            results.push(
                div()
                    .flex()
                    .child(action(
                        "manifests-retry",
                        "Try again",
                        "Try again",
                        Variant::Outline,
                        None,
                        |this, _, cx| this.inspect_manifests(cx),
                        cx,
                    ))
                    .into_any_element(),
            );
        } else if let Some(inspection) = inspection {
            results.push(self.manifest_diagnostics(project, &inspection.diagnostics, cx));
            results.push(self.manifest_objects(project, inspection, cx));
            results.extend(self.manifest_cluster_comparison(project, cx));
            results.extend(self.manifest_comparison(project, cx));
        }
        let column = |basis: f32, grow: f32| {
            div()
                .flex()
                .flex_col()
                .gap(px(16.))
                .min_w_0()
                .flex_basis(px(basis))
                .flex_shrink_1()
                .flex_grow(grow)
        };
        body.children(project.closing.then(|| closing(cx)))
            .child(self.manifest_toolbar(project, cx))
            .children(project.notice.as_ref().map(notice))
            // The tree goes beside the results on a wide page and above them on a narrow one.
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_start()
                    .gap(px(16.))
                    .child(column(260., 1.).child(self.manifest_files(project, inspection, cx)))
                    .child(column(560., 999.).children(results)),
            )
    }

    fn manifest_toolbar(&self, project: &Project, cx: &mut Context<Self>) -> AnyElement {
        let inspection = project.inspection.data();
        let block = self.manifest_plan_block();
        let reading = project.reload.as_ref().map(|_| "Reading the files again.");
        let review = action(
            "manifest-review",
            "Review plan",
            "Review plan",
            Variant::Default,
            block.or(reading),
            |this, window, cx| this.review_manifests(window, cx),
            cx,
        );
        let no_objects = inspection
            .is_none_or(|inspection| inspection.objects.is_empty())
            .then_some("This entry has no objects.");
        let check = action(
            "manifest-schemas",
            "Check schemas",
            "Check schemas",
            Variant::Outline,
            project.busy().or(no_objects),
            |this, _, cx| this.check_manifest_schemas(cx),
            cx,
        );
        // Without a cluster everything else on the page still works, so the reason is on the page.
        let context = &self.manifest_projects.context;
        let target = match block {
            Some(reason) => format!("Review plan is off. {reason}"),
            None => format!(
                "Review plan reads the files again and checks every object in {context} before anything changes."
            ),
        };
        div()
            .id("manifest-toolbar")
            .test_support()
            .flex()
            .flex_col()
            .gap(px(8.))
            .w_full()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_end()
                    .gap(px(12.))
                    .child(field(
                        "Entry",
                        320.,
                        Select::new(&project.pickers.entries)
                            .id("manifest-entry")
                            .accessibility_label("Entry")
                            .placeholder("Choose an entry")
                            .disabled(inspection.is_none())
                            .h(px(28.))
                            .text_xs()
                            .w_full()
                            .into_any_element(),
                    ))
                    .child(field(
                        "Default namespace",
                        176.,
                        Input::new(&project.namespace)
                            .id("manifest-namespace")
                            .aria_label("Default namespace")
                            .text_xs()
                            .h_7()
                            .into_any_element(),
                    ))
                    .child(check)
                    .child(review),
            )
            .child(note("manifest-review-note", target))
            .children(
                inspection
                    .map(|inspection| note("manifest-schema-state", text::schemas(inspection))),
            )
            .into_any_element()
    }
}

fn field(label: &'static str, width: f32, control: AnyElement) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .w(px(width))
        .max_w_full()
        .child(ui::muted(ui::xs(label)))
        .child(control)
}

/// Closing loses the edits, because `KubeCove` keeps them only in memory.
fn closing(cx: &mut Context<Inspector>) -> AnyElement {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(8.))
        .child(div().flex_1().min_w(px(240.)).child(caution(
            "manifest-closing",
            "Close this project? Its draft edits are only in KubeCove and will be lost. Your files on disk do not change.",
        )))
        .child(action(
            "manifest-keep",
            "Keep project",
            "Keep project",
            Variant::Outline,
            None,
            |this, _, cx| this.keep_manifest_project(cx),
            cx,
        ))
        .child(action(
            "manifest-discard",
            "Close and discard",
            "Close and discard",
            Variant::Destructive,
            None,
            |this, _, cx| this.close_manifest_project(true, cx),
            cx,
        ))
        .into_any_element()
}

fn notice(notice: &Notice) -> AnyElement {
    match notice {
        Notice::Changed(changes) => {
            let mut text = format!(
                "{} This is the new preview. Check it before you review.",
                text::files_changed(&changes.changed)
            );
            if !changes.kept.is_empty() {
                text.push_str(&format!(
                    " Your edits are kept, without the change on disk: {}.",
                    changes.kept.join(", ")
                ));
            }
            caution("manifest-files-changed", text)
        }
        Notice::Unchanged => note(
            "manifest-files-unchanged",
            "The files are the same as in this preview.",
        ),
        Notice::Failed(message) => caution(
            "manifest-files-failed",
            format!(
                "The files could not be read again, so nothing was reviewed. {message} This preview shows the last files that could be read."
            ),
        ),
    }
}
