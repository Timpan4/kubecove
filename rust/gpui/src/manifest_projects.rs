//! The Manifests page: a folder or files of the user, rendered offline and compared before a
//! reviewed Plan applies them (ADR 0047).
//!
//! `project` and `draft` own the state, `reads` and `review` its reads, and the other modules
//! render it. The project keeps the files it read, so a preview, a comparison and an owner lookup
//! all speak about the same bytes.
//!
//! `inspector.rs` declares this file with `#[path]`, so `super` is `crate::inspector`.

use super::request::{Fetch, InFlight, Query};
use super::{Inspector, Page, area};
use crate::backend::ManifestSource;
use gpui_kit::component::input::InputState;
use gpui_kit::component::searchable_list::SearchableListItem;
use gpui_kit::component::select::{SearchableVec, SelectState};
use gpui_kit::{AnyElement, Context, Entity, SharedString, Subscription, Window};
use kubecove_lib::models::{
    AppError, ManifestCompareSource, ManifestComparison, ManifestEntryRef, ManifestLiveComparison,
    ManifestProjectInspection, ManifestSkippedFile, PlanInputFile, PlanObjectRef,
};
use std::collections::HashMap;
use std::sync::Arc;

#[path = "manifest_projects/cluster_view.rs"]
mod cluster_view;
#[path = "manifest_projects/compare_view.rs"]
mod compare_view;
#[path = "manifest_projects/conceal.rs"]
mod conceal;
#[path = "manifest_projects/draft.rs"]
mod draft;
#[path = "manifest_projects/files_view.rs"]
mod files_view;
#[path = "manifest_projects/objects_view.rs"]
mod objects_view;
#[path = "manifest_projects/project.rs"]
mod project;
#[path = "manifest_projects/reads.rs"]
mod reads;
#[path = "manifest_projects/review.rs"]
mod review;
#[path = "manifest_projects/source.rs"]
mod source;
#[path = "manifest_projects/text.rs"]
mod text;
#[path = "manifest_projects/toolbar.rs"]
mod toolbar;

pub(super) struct ManifestProjects {
    /// The context a cluster comparison and a Plan use.
    context: String,
    /// The native dialog, or the read of what it returned.
    opening: Option<InFlight>,
    /// Why nothing was opened. The open project stays.
    error: Option<AppError>,
    project: Option<Project>,
}

type Choices = SelectState<SearchableVec<Choice>>;

/// A picker option. `value` is the entry key or the path of a values file.
#[derive(Clone)]
struct Choice {
    value: SharedString,
    title: SharedString,
}

impl SearchableListItem for Choice {
    type Value = SharedString;
    fn value(&self) -> &SharedString {
        &self.value
    }
    fn title(&self) -> SharedString {
        self.title.clone()
    }
}

struct Project {
    label: String,
    source: ManifestSource,
    /// What every result below was made from, with the user's edits.
    draft: draft::Draft,
    skipped: Vec<ManifestSkippedFile>,
    entry: Option<ManifestEntryRef>,
    check_schemas: bool,
    inspection: Query<ManifestProjectInspection>,
    /// Reads the files again, for "Reload files" or before a review.
    reload: Option<InFlight>,
    /// What the last reload found, until the next one.
    notice: Option<Notice>,
    /// Whether closing waits for the user, because it loses an edit.
    closing: bool,
    pickers: EntryPickers,
    comparison: Option<EntryComparison>,
    live: Option<ClusterComparison>,
    namespace: Entity<InputState>,
    /// The open file.
    pane: Option<source::Pane>,
    /// The rendered YAML that shows, by the index of its object.
    yaml: HashMap<usize, Arc<[SharedString]>>,
    /// How many rows each long list shows.
    rows: HashMap<&'static str, usize>,
    _subscriptions: Vec<Subscription>,
}

struct EntryPickers {
    entries: Entity<Choices>,
    others: Entity<Choices>,
    /// A new inspection has to fill the pickers.
    stale: bool,
    /// The sources `others` lists, with their picker values.
    options: Vec<(SharedString, ManifestCompareSource)>,
}

enum Notice {
    /// The files on disk differ from the ones that were previewed.
    Changed(draft::Reread),
    Unchanged,
    /// The files could not be taken over, so nothing was reviewed.
    Failed(String),
}

struct EntryComparison {
    /// Two values files. Otherwise two entries.
    values: bool,
    read: Fetch<ManifestComparison, AppError>,
}

struct ClusterComparison {
    object: PlanObjectRef,
    read: Fetch<ManifestLiveComparison, AppError>,
    /// The local, admission and live YAML as lines.
    yaml: [Option<Arc<[SharedString]>>; 3],
}

impl ManifestProjects {
    pub(super) fn new(_window: &mut Window, _cx: &mut Context<Inspector>) -> Self {
        Self {
            context: String::new(),
            opening: None,
            error: None,
            project: None,
        }
    }

    /// The files of the open project, for an owner lookup. They can hold the durable source.
    pub(super) fn files(&self) -> &[PlanInputFile] {
        self.project
            .as_ref()
            .map_or(&[], |project| project.draft.files())
    }

    /// The name of the open project.
    pub(super) fn label(&self) -> Option<&str> {
        self.project.as_ref().map(|project| project.label.as_str())
    }
}

impl Inspector {
    /// Called by `sync_areas`: follows the scope while the page shows, and stops its reads when it
    /// closes. The project itself needs no cluster, so it survives both.
    pub(super) fn sync_manifest_projects(&mut self, cx: &mut Context<Self>) {
        let shown = self.page == Page::Manifests;
        let context = self.scope.context.clone();
        let state = &mut self.manifest_projects;
        let moved = shown && state.context != context;
        if moved {
            state.context = context;
        }
        let Some(project) = &mut state.project else {
            return;
        };
        if moved {
            // A comparison and a review speak about the context they were started for.
            project.live = None;
            project.reload = None;
        }
        if !shown {
            project.pause();
        } else if project.inspection.pending() && !project.inspection.fetching() {
            self.inspect_manifests(cx);
        }
    }

    pub(super) fn manifest_projects_page(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let context = self.scope.context.clone();
        area::page(
            "folder-open",
            "Manifests",
            context,
            self.manifest_header_actions(cx),
            self.manifest_projects_body(window, cx),
        )
    }
}
