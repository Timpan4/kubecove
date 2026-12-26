//! Reading the files again, and the Plan of exactly what was previewed.

use super::super::Inspector;
use super::{Notice, text};
use gpui_kit::{Context, Window};
use kubecove_lib::models::{
    AppError, ManifestEntryKind, ManifestProjectFiles, PlanIntent, PlanRequest,
};

/// What to do once the files were read again.
#[derive(Clone, Copy, PartialEq, Eq)]
enum After {
    Show,
    /// Open the review, but only when the files are still the previewed ones.
    Review,
}

impl Inspector {
    pub(super) fn reload_manifests(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reread_manifests(After::Show, window, cx);
    }

    /// Reads the files again, then opens the review when nothing changed on disk.
    pub(super) fn review_manifests(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.manifest_plan_block().is_none() {
            self.reread_manifests(After::Review, window, cx);
        }
    }

    /// Why the entry cannot be reviewed now.
    pub(super) fn manifest_plan_block(&self) -> Option<&'static str> {
        let state = &self.manifest_projects;
        let project = state.project.as_ref()?;
        project
            .busy()
            .or_else(|| text::plan_block(project.inspection.data()?))
            .or_else(|| state.context.is_empty().then_some(text::NOT_CONNECTED))
    }

    fn reread_manifests(&mut self, after: After, window: &mut Window, cx: &mut Context<Self>) {
        let Some(project) = &mut self.manifest_projects.project else {
            return;
        };
        if project.reload.is_some() {
            return;
        }
        project.notice = None;
        let read = self.backend.read_manifest_source(project.source.clone());
        let task = cx.spawn_in(window, async move |this, cx| {
            let result = read.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.show_reread(after, result, window, cx);
                cx.notify();
            });
        });
        project.reload = Some(task.into());
        cx.notify();
    }

    fn show_reread(
        &mut self,
        after: After,
        result: Result<ManifestProjectFiles, AppError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = &mut self.manifest_projects.project else {
            return;
        };
        project.reload = None;
        let result = result.map_err(|error| error.message).and_then(|read| {
            let changes = project.draft.reread(read.files)?;
            project.skipped = read.skipped;
            Ok(changes)
        });
        let changes = match result {
            Ok(changes) => changes,
            Err(message) => {
                project.notice = Some(Notice::Failed(message));
                return;
            }
        };
        if !changes.changed.is_empty() {
            // Nobody has seen the new files yet, so a review has to wait for their preview.
            project.notice = Some(Notice::Changed(changes));
            self.refresh_manifest_source(window, cx);
            self.preview_changed_manifests(cx);
            return;
        }
        match after {
            After::Show => project.notice = Some(Notice::Unchanged),
            After::Review => self.open_manifest_plan(window, cx),
        }
    }

    fn open_manifest_plan(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The user can edit or move on while the files are read.
        if self.manifest_plan_block().is_some()
            || self.manifest_projects.context != self.scope.context
        {
            return;
        }
        let cluster_context = self.manifest_projects.context.clone();
        let Some(project) = &mut self.manifest_projects.project else {
            return;
        };
        let kustomize_entry = project
            .entry
            .as_ref()
            .filter(|entry| entry.kind == ManifestEntryKind::Kustomize)
            .map(|entry| entry.path.clone());
        let request = PlanRequest {
            cluster_context,
            intent: PlanIntent::Manifests {
                files: project.draft.files().to_vec(),
                kustomize_entry,
                default_namespace: project.default_namespace(cx),
            },
            on_failure: Default::default(),
            yaml_encoding: Default::default(),
            kubeconfig_env_var: None,
        };
        // The Plan can change the object that this comparison read.
        project.live = None;
        self.open_plan("manifests", request, window, cx);
    }
}
