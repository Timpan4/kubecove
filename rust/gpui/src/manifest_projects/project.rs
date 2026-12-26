//! The state of the open project: its files with their edits, and the pickers.

use super::super::Inspector;
use super::super::request::Query;
use super::draft::Draft;
use super::{Choice, EntryPickers, Project, text};
use crate::backend::PickedManifests;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::select::{SearchableVec, SelectEvent, SelectState};
use gpui_kit::{AppContext, Context, SharedString, Window};
use kubecove_lib::models::ManifestProjectFiles;

/// Rows a long list shows at first, and adds with "Show more".
pub(super) const ROWS: usize = 100;

impl Project {
    pub(super) fn new(
        picked: PickedManifests,
        window: &mut Window,
        cx: &mut Context<Inspector>,
    ) -> Self {
        let entries = cx
            .new(|cx| SelectState::new(SearchableVec::new(Vec::<Choice>::new()), None, window, cx));
        let others = cx
            .new(|cx| SelectState::new(SearchableVec::new(Vec::<Choice>::new()), None, window, cx));
        let namespace = cx.new(|cx| InputState::new(window, cx).placeholder("Not set"));
        let subscriptions = vec![
            cx.subscribe_in(&entries, window, |this, _, event, _, cx| {
                if let SelectEvent::Confirm(Some(chosen)) = event {
                    this.select_manifest_entry(chosen, cx);
                }
            }),
            cx.subscribe_in(&others, window, |this, _, event, _, cx| {
                if matches!(event, SelectEvent::Confirm(_))
                    && let Some(project) = &mut this.manifest_projects.project
                {
                    project.comparison = None;
                    cx.notify();
                }
            }),
            cx.subscribe_in(&namespace, window, |this, _, event, _, cx| {
                // The namespace decides which live object is compared.
                if matches!(event, InputEvent::Change)
                    && let Some(project) = &mut this.manifest_projects.project
                {
                    project.live = None;
                    cx.notify();
                }
            }),
        ];
        let ManifestProjectFiles {
            label,
            files,
            skipped,
        } = picked.files;
        Self {
            label,
            source: picked.source,
            draft: Draft::new(files),
            skipped,
            entry: None,
            check_schemas: false,
            inspection: Query::default(),
            reload: None,
            notice: None,
            closing: false,
            pickers: EntryPickers {
                entries,
                others,
                stale: false,
                options: Vec::new(),
            },
            comparison: None,
            live: None,
            namespace,
            pane: None,
            yaml: Default::default(),
            rows: Default::default(),
            _subscriptions: subscriptions,
        }
    }

    /// Drops everything that was made from the previous files, entry or schema choice.
    pub(super) fn clear_results(&mut self) {
        self.inspection = Query::default();
        self.comparison = None;
        self.live = None;
        self.yaml.clear();
        self.rows.clear();
    }

    /// Stops the reads. Finished results stay.
    pub(super) fn pause(&mut self) {
        self.inspection.cancel();
        self.reload = None;
        if self
            .comparison
            .as_ref()
            .is_some_and(|comparison| comparison.read.loading())
        {
            self.comparison = None;
        }
        if self.live.as_ref().is_some_and(|live| live.read.loading()) {
            self.live = None;
        }
    }

    pub(super) fn limit(&self, list: &'static str) -> usize {
        self.rows.get(list).copied().unwrap_or(ROWS)
    }

    pub(super) fn default_namespace(&self, cx: &Context<Inspector>) -> Option<String> {
        let namespace = self.namespace.read(cx).value().trim().to_owned();
        (!namespace.is_empty()).then_some(namespace)
    }

    /// Why nothing can use the files or the results now.
    pub(super) fn busy(&self) -> Option<&'static str> {
        if self.draft.pending() {
            Some(text::DRAFT)
        } else if self.inspection.data().is_none() || self.inspection.pending() {
            Some(text::WAIT)
        } else {
            None
        }
    }

    /// Fills the pickers once after each inspection. The page calls it, because a picker needs the
    /// window.
    pub(super) fn sync_pickers(&mut self, window: &mut Window, cx: &mut Context<Inspector>) {
        if !std::mem::take(&mut self.pickers.stale) {
            return;
        }
        let Some(inspection) = self.inspection.data() else {
            return;
        };
        self.entry.clone_from(&inspection.selected);
        let entries: Vec<Choice> = inspection
            .entries
            .iter()
            .map(|item| Choice {
                value: text::entry_key(&item.entry).into(),
                title: text::entry(item).into(),
            })
            .collect();
        let options =
            text::compare_options(inspection).map_or_else(Vec::new, |(_, options)| options);
        let mut choices = Vec::with_capacity(options.len());
        self.pickers.options.clear();
        for (index, (source, title)) in options.into_iter().enumerate() {
            let value = SharedString::from(index.to_string());
            choices.push(Choice {
                value: value.clone(),
                title: title.into(),
            });
            self.pickers.options.push((value, source));
        }
        let selected = self
            .entry
            .as_ref()
            .map(|entry| SharedString::from(text::entry_key(entry)));
        self.pickers.entries.update(cx, |picker, cx| {
            picker.set_items(SearchableVec::new(entries), window, cx);
            match &selected {
                Some(selected) => picker.set_selected_value(selected, window, cx),
                None => picker.set_selected_index(None, window, cx),
            }
        });
        self.pickers.others.update(cx, |picker, cx| {
            picker.set_items(SearchableVec::new(choices), window, cx);
            picker.set_selected_index(None, window, cx);
        });
    }
}
