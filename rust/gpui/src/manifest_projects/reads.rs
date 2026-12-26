//! What the page reads. A read belongs to the state it fills, so a new entry, changed files,
//! another context or leaving the page cancels it.

use super::super::request::Fetch;
use super::super::{Inspector, Page};
use super::conceal::{conceal_value, split};
use super::project::ROWS;
use super::{ClusterComparison, EntryComparison, Project, text};
use crate::backend::ManifestPick;
use gpui_kit::{Context, Window};
use kubecove_lib::models::{
    AppError, AppErrorKind, ManifestCompareRequest, ManifestCompareSource, ManifestLiveComparison,
    ManifestLiveComparisonRequest, ManifestProjectInspection, ManifestProjectRequest,
    PlanObjectRef,
};

impl Inspector {
    /// Opens the native dialog. The open project stays until something else was picked and read.
    pub(super) fn pick_manifests(
        &mut self,
        pick: ManifestPick,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.manifest_projects.opening.is_some() {
            return;
        }
        self.manifest_projects.error = None;
        let read = self.backend.pick_manifest_project(pick);
        let task = cx.spawn_in(window, async move |this, cx| {
            let result = read.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.manifest_projects.opening = None;
                match result {
                    Ok(Some(picked)) if picked.files.files.is_empty() => {
                        this.manifest_projects.error = Some(AppError::new(
                            "This selection has no file that KubeCove reads.",
                            AppErrorKind::Validation,
                        ));
                    }
                    Ok(Some(picked)) => {
                        let project = Project::new(picked, window, cx);
                        this.manifest_projects.project = Some(project);
                        // The dialog can outlive the page. `sync_manifest_projects` reads then.
                        if this.page == Page::Manifests {
                            this.inspect_manifests(cx);
                        }
                    }
                    Ok(None) => {}
                    Err(error) => this.manifest_projects.error = Some(error),
                }
                cx.notify();
            });
        });
        self.manifest_projects.opening = Some(task.into());
        cx.notify();
    }

    /// Closes the project, but asks first when that loses an edit.
    pub(super) fn close_manifest_project(&mut self, discard: bool, cx: &mut Context<Self>) {
        let state = &mut self.manifest_projects;
        if let Some(project) = &mut state.project
            && !discard
            && project.draft.any_changed()
        {
            project.closing = true;
        } else {
            state.project = None;
            state.error = None;
        }
        cx.notify();
    }

    pub(super) fn keep_manifest_project(&mut self, cx: &mut Context<Self>) {
        if let Some(project) = &mut self.manifest_projects.project {
            project.closing = false;
            cx.notify();
        }
    }

    /// Renders the chosen entry. This reads no cluster.
    pub(super) fn inspect_manifests(&mut self, cx: &mut Context<Self>) {
        let Some(project) = &mut self.manifest_projects.project else {
            return;
        };
        project.inspection.clear_failure();
        let request = ManifestProjectRequest {
            files: project.draft.files().to_vec(),
            entry: project.entry.clone(),
            check_schemas: project.check_schemas,
            yaml_encoding: Default::default(),
        };
        let read = self.timings.measure(
            "inspect_manifest_project",
            self.backend.inspect_manifest_project(request),
        );
        // The project owns this read, so it only settles the files and entry it was started for.
        project.inspection.start(cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| this.show_inspection(result, cx));
        }));
        cx.notify();
    }

    fn show_inspection(
        &mut self,
        result: Result<ManifestProjectInspection, AppError>,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = &mut self.manifest_projects.project else {
            return;
        };
        // Changed files can lack the selected entry. The first one is better than a page without
        // a way back.
        if project.entry.is_some()
            && result
                .as_ref()
                .is_err_and(|error| error.kind == AppErrorKind::Validation)
        {
            project.entry = None;
            project.inspection.cancel();
            self.inspect_manifests(cx);
            return;
        }
        project.inspection.settle(result);
        project.pickers.stale = true;
        cx.notify();
    }

    /// Renders files that changed. A schema check can download, so it has to be asked for again.
    pub(super) fn preview_changed_manifests(&mut self, cx: &mut Context<Self>) {
        if let Some(project) = &mut self.manifest_projects.project {
            project.check_schemas = false;
            project.clear_results();
            self.inspect_manifests(cx);
        }
    }

    /// Uses the edits, and renders the project with them.
    pub(super) fn preview_manifest_draft(&mut self, cx: &mut Context<Self>) {
        let Some(project) = &mut self.manifest_projects.project else {
            return;
        };
        if !project.draft.pending() {
            return;
        }
        let failure = project.draft.commit().err();
        let failed = failure.is_some();
        if let Some(pane) = &mut project.pane {
            pane.error = failure;
        }
        project.notice = None;
        if failed {
            cx.notify();
        } else {
            self.preview_changed_manifests(cx);
        }
    }

    pub(super) fn select_manifest_entry(&mut self, chosen: &str, cx: &mut Context<Self>) {
        let Some(project) = &mut self.manifest_projects.project else {
            return;
        };
        let entry = project.inspection.data().and_then(|inspection| {
            let mut entries = inspection.entries.iter().map(|item| &item.entry);
            entries.find(|entry| text::entry_key(entry) == chosen)
        });
        let Some(entry) = entry.cloned() else {
            return;
        };
        if project.entry.as_ref() != Some(&entry) {
            project.entry = Some(entry);
            self.preview_changed_manifests(cx);
        }
    }

    pub(super) fn check_manifest_schemas(&mut self, cx: &mut Context<Self>) {
        if let Some(project) = &mut self.manifest_projects.project {
            project.check_schemas = true;
            project.clear_results();
            self.inspect_manifests(cx);
        }
    }

    pub(super) fn compare_manifests(&mut self, cx: &mut Context<Self>) {
        let Some(project) = &mut self.manifest_projects.project else {
            return;
        };
        let left = project
            .inspection
            .data()
            .and_then(text::compare_options)
            .map(|(left, _)| left);
        let chosen = project.pickers.others.read(cx).selected_value().cloned();
        let right = project
            .pickers
            .options
            .iter()
            .find(|(value, _)| Some(value) == chosen.as_ref())
            .map(|(_, source)| source.clone());
        let (Some(left), Some(right)) = (left, right) else {
            return;
        };
        let values = matches!(left, ManifestCompareSource::Values { .. });
        let read = self.timings.measure(
            "compare_manifest_entries",
            self.backend
                .compare_manifest_entries(ManifestCompareRequest {
                    files: project.draft.files().to_vec(),
                    left,
                    right,
                    yaml_encoding: Default::default(),
                }),
        );
        let task = cx.spawn(async move |this, cx| {
            let result = read.await.map(|mut result| {
                result.values.iter_mut().for_each(conceal_value);
                result
            });
            let _ = this.update(cx, |this, cx| {
                if let Some(project) = &mut this.manifest_projects.project
                    && let Some(comparison) = &mut project.comparison
                {
                    comparison.read = settled(result);
                }
                cx.notify();
            });
        });
        project.comparison = Some(EntryComparison {
            values,
            read: Fetch::start(task),
        });
        cx.notify();
    }

    /// Asks for one dry run and one read of the live object. Nothing is written.
    pub(super) fn compare_manifest_object(
        &mut self,
        object: PlanObjectRef,
        cx: &mut Context<Self>,
    ) {
        let cluster_context = self.manifest_projects.context.clone();
        let Some(project) = &mut self.manifest_projects.project else {
            return;
        };
        let Some(entry) = project
            .entry
            .clone()
            .filter(|_| !cluster_context.is_empty())
        else {
            return;
        };
        let read = self.timings.measure(
            "compare_manifest_with_live",
            self.backend
                .compare_manifest_with_live(ManifestLiveComparisonRequest {
                    cluster_context,
                    files: project.draft.files().to_vec(),
                    entry,
                    object: object.clone(),
                    default_namespace: project.default_namespace(cx),
                    yaml_encoding: Default::default(),
                    kubeconfig_env_var: None,
                }),
        );
        let task = cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(project) = &mut this.manifest_projects.project
                    && let Some(live) = &mut project.live
                {
                    live.settle(result);
                }
                cx.notify();
            });
        });
        project.live = Some(ClusterComparison {
            object,
            read: Fetch::start(task),
            yaml: Default::default(),
        });
        cx.notify();
    }

    pub(super) fn close_cluster_comparison(&mut self, cx: &mut Context<Self>) {
        if let Some(project) = &mut self.manifest_projects.project {
            project.live = None;
            cx.notify();
        }
    }

    /// Shows or hides the rendered YAML of the object at `index`.
    pub(super) fn toggle_manifest_yaml(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(project) = &mut self.manifest_projects.project else {
            return;
        };
        if project.yaml.remove(&index).is_none()
            && let Some(item) = project
                .inspection
                .data()
                .and_then(|inspection| inspection.objects.get(index))
        {
            project.yaml.insert(index, split(&item.yaml));
        }
        cx.notify();
    }

    pub(super) fn show_more_manifests(&mut self, list: &'static str, cx: &mut Context<Self>) {
        if let Some(project) = &mut self.manifest_projects.project {
            let shown = project.limit(list);
            project.rows.insert(list, shown + ROWS);
            cx.notify();
        }
    }

    /// Opens the Manifests page at the source an owner lookup named. Without one it shows the
    /// project as the user left it.
    pub(in crate::inspector) fn open_manifest_draft(
        &mut self,
        source: Option<(String, Option<u32>)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_page(Page::Manifests, cx);
        // Leaving can wait for the user's answer about an open draft or session.
        if self.page != Page::Manifests {
            return;
        }
        if let Some((path, line)) = source {
            self.open_manifest_source(&path, line, false, window, cx);
        }
        self.page_scroll.set_offset(Default::default());
        cx.notify();
    }
}

fn settled<T>(result: Result<T, AppError>) -> Fetch<T, AppError> {
    match result {
        Ok(value) => Fetch::Ready(value),
        Err(error) => Fetch::Failed(error),
    }
}

impl ClusterComparison {
    fn settle(&mut self, result: Result<ManifestLiveComparison, AppError>) {
        if let Ok(result) = &result {
            self.yaml = [&result.local, &result.admission, &result.live]
                .map(|part| part.yaml.as_deref().map(split));
        }
        self.read = settled(result);
    }
}
