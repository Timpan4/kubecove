//! Files for the repository that owns the Flux installation. KubeCove prepares them and can write
//! them to a folder. It never applies or pushes them.

use super::super::Inspector;
use super::super::controls::{Variant, button};
use super::super::request::{InFlight, Query};
use super::line;
use crate::targets::TestSupportExt;
use crate::theme::{MONO, Tokens};
use crate::ui;
use gpui_kit::base::A11yDisabledExt;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::{AnyElement, Context, Entity, Role, SharedString, Window, div, prelude::*, px};
use kubecove_lib::models::{
    AppError, FluxAdminExport, FluxAdminExportRequest, FluxExportFile, FluxExportPurpose,
};

const TITLE: &str = "Files for the owning repository";

pub(super) struct Export {
    version: Entity<InputState>,
    query: Query<FluxAdminExport>,
    /// Why the files were not asked for.
    refused: Option<&'static str>,
    /// The folder dialog and the write after it.
    saving: Option<InFlight>,
    /// Where the shown files went, or why they did not.
    saved: Option<Result<String, AppError>>,
}

impl Export {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Inspector>) -> Self {
        Self {
            version: cx.new(|cx| InputState::new(window, cx)),
            query: Query::default(),
            refused: None,
            saving: None,
            saved: None,
        }
    }

    /// Drops the prepared files. The typed version stays.
    pub(super) fn clear(&mut self) {
        self.query = Query::default();
        self.refused = None;
        self.saving = None;
        self.saved = None;
    }

    /// Drops a read in flight. An open folder dialog goes on.
    pub(super) fn cancel(&mut self) {
        self.query.cancel();
    }
}

/// `text` as a line that reports a problem.
fn alert(id: &'static str, text: String) -> AnyElement {
    ui::xs(text.clone())
        .min_w_0()
        .text_color(Tokens::destructive())
        .id(id)
        .test_support()
        .role(Role::Alert)
        .aria_label(text)
        .into_any_element()
}

impl Inspector {
    fn prepare_flux_files(&mut self, purpose: FluxExportPurpose, cx: &mut Context<Self>) {
        let Some((context, _)) = self.gitops_admin.scope.clone() else {
            return;
        };
        // The files in the open folder dialog are the ones that show.
        if self.gitops_admin.export.saving.is_some() {
            return;
        }
        let version = self.gitops_admin.export.version.read(cx).value();
        let version = version.trim().to_owned();
        self.gitops_admin.export.clear();
        if purpose == FluxExportPurpose::Upgrade && version.is_empty() {
            self.gitops_admin.export.refused = Some("Enter the Flux version to move to.");
            cx.notify();
            return;
        }
        let read = self.timings.measure(
            "export_flux_administration",
            self.backend
                .export_flux_administration(FluxAdminExportRequest {
                    cluster_context: context,
                    purpose,
                    version: (!version.is_empty()).then_some(version),
                    kubeconfig_env_var: None,
                }),
        );
        let task = cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                this.gitops_admin.export.query.settle(result);
                cx.notify();
            });
        });
        self.gitops_admin.export.query.start(task);
        cx.notify();
    }

    fn save_flux_files(&mut self, files: Vec<FluxExportFile>, cx: &mut Context<Self>) {
        if self.gitops_admin.export.saving.is_some() {
            return;
        }
        self.gitops_admin.export.saved = None;
        let read = self.backend.save_flux_administration(files);
        let task = cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                let export = &mut this.gitops_admin.export;
                export.saving = None;
                export.saved = result.transpose();
                cx.notify();
            });
        });
        self.gitops_admin.export.saving = Some(task.into());
        cx.notify();
    }

    pub(super) fn flux_export_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let state = &self.gitops_admin.export;
        let buttons = [
            ("Prepare bootstrap files", FluxExportPurpose::Bootstrap),
            ("Prepare upgrade files", FluxExportPurpose::Upgrade),
            ("Prepare recovery files", FluxExportPurpose::Recovery),
        ]
        .map(|(label, purpose)| {
            button(Variant::Outline, 28., false)
                .child(label)
                .id(SharedString::from(format!("gitops-admin-prepare:{label}")))
                .test_support()
                .role(Role::Button)
                .aria_label(label)
                .on_click(cx.listener(move |this, _, _, cx| this.prepare_flux_files(purpose, cx)))
        });
        let status = if let Some(refused) = state.refused {
            Some(alert("gitops-admin-export-error", refused.to_owned()))
        } else if let Some(error) = state.query.failure() {
            Some(alert("gitops-admin-export-error", error.message.clone()))
        } else {
            state
                .query
                .fetching()
                .then(|| line("gitops-admin-export-loading", "Preparing files".to_owned()))
        };
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .pt(px(8.))
            .border_t_1()
            .border_color(Tokens::border())
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .child(ui::medium(ui::xs("Flux version")))
                    .child(
                        div().w(px(120.)).child(
                            Input::new(&state.version)
                                .id("gitops-admin-flux-version")
                                .aria_label("Flux version"),
                        ),
                    )
                    .children(buttons),
            )
            .children(status)
            .children(state.query.data().map(|export| self.flux_files(export, cx)))
            .into_any_element()
    }

    fn flux_files(&self, export: &FluxAdminExport, cx: &mut Context<Self>) -> AnyElement {
        let state = &self.gitops_admin.export;
        let repository = export
            .repository
            .clone()
            .unwrap_or_else(|| "No Flux source names the owning repository.".to_owned());
        let files = export.files.iter().enumerate().map(|(index, file)| {
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(
                    ui::medium(ui::xs(file.path.clone()))
                        .min_w_0()
                        .id(SharedString::from(format!("gitops-admin-file:{index}")))
                        .test_support()
                        .aria_label(file.path.clone()),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("gitops-admin-content:{index}")))
                        .test_support()
                        .aria_label(file.content.clone())
                        .overflow_x_scroll()
                        .p(px(8.))
                        .rounded(px(6.))
                        .border_1()
                        .border_color(Tokens::border())
                        .bg(Tokens::background())
                        .children(file.content.lines().map(|text| {
                            // An empty element has no height, so a blank line needs a space.
                            let text = if text.is_empty() { " " } else { text };
                            ui::xs(text.to_owned())
                                .font_family(MONO)
                                .whitespace_nowrap()
                        })),
                )
        });
        let steps = export.steps.iter().enumerate().map(|(index, step)| {
            div()
                .flex()
                .gap(px(6.))
                .child(ui::muted(ui::xs(format!("{}.", index + 1))).flex_none())
                .child(line(format!("gitops-admin-step:{index}"), step.clone()))
        });
        let notices =
            export.notices.iter().enumerate().map(|(index, notice)| {
                line(format!("gitops-admin-notice:{index}"), notice.clone())
            });
        let saving = state.saving.is_some();
        let contents = export.files.clone();
        // Some exports are only steps, such as an upgrade without Flux Operator.
        let save =
            (!contents.is_empty()).then(|| {
                button(Variant::Outline, 28., saving)
                    .child(ui::icon("download", 12., Tokens::foreground()))
                    .child("Save files to folder")
                    .id("gitops-admin-save-files")
                    .test_support()
                    .role(Role::Button)
                    .aria_label("Save files to folder")
                    .when(!saving, |button| {
                        button.on_click(cx.listener(move |this, _, _, cx| {
                            this.save_flux_files(contents.clone(), cx)
                        }))
                    })
                    .a11y_disabled(saving)
            });
        let saved = state.saved.as_ref().map(|saved| match saved {
            Ok(folder) => ui::xs(format!("Saved to {folder}."))
                .min_w_0()
                .id("gitops-admin-saved")
                .test_support()
                .role(Role::Status)
                .aria_label(format!("Saved to {folder}."))
                .into_any_element(),
            Err(error) => alert("gitops-admin-save-error", error.message.clone()),
        });
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .p(px(10.))
            .rounded(px(8.))
            .border_1()
            .border_color(Tokens::border())
            .child(ui::medium(ui::xs(TITLE)))
            .child(line("gitops-admin-repository", repository))
            .children(files)
            .children(steps)
            .children(notices)
            .children(save.map(|save| {
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .child(save)
                    .children(saved)
            }))
            .id("gitops-admin-export")
            .test_support()
            .role(Role::Group)
            .aria_label(TITLE)
            .into_any_element()
    }
}
