//! Revisions tab of a workload's detail panel, mirroring
//! `DeploymentRevisionsTab.svelte` and its pane-width breakpoint.

use super::Inspector;
use super::controls::{diff_colors, diff_pre};
use super::detail::{Detail, ResourceDetail};
use super::request::Query;
use crate::targets::ObservedElement;
use crate::targets::TestSupportExt;
use crate::theme::{MONO, Tokens};
use crate::ui;
use crate::unified_diff::{self, DiffLine};
use gpui_kit::component::select::{SearchableVec, Select, SelectEvent, SelectState};
use gpui_kit::{
    AnyElement, AppContext, Context, Div, Entity, ScrollHandle, SharedString, Stateful,
    Subscription, Window, div, prelude::*, px,
};
use kubecove_lib::models::AppErrorKind;
mod history;
use history::{History, Revision};

type Choices = SelectState<SearchableVec<RevisionChoice>>;

/// A comparison option keyed by ReplicaSet name, as the web `SelectItem` value is:
/// two ReplicaSets can carry the same revision number and so the same label.
#[derive(Clone)]
struct RevisionChoice {
    name: SharedString,
    title: SharedString,
}
impl gpui_kit::component::searchable_list::SearchableListItem for RevisionChoice {
    type Value = SharedString;
    fn value(&self) -> &SharedString {
        &self.name
    }
    fn title(&self) -> SharedString {
        self.title.clone()
    }
}

pub(super) struct RevisionsState {
    /// The revisions read, which owns its task.
    load: Query<History, AppErrorKind>,
    scroll: ScrollHandle,
    selected: Option<String>,
    comparison: Option<String>,
    picker: Option<Entity<Choices>>,
    diff: Vec<DiffLine>,
    /// The diff text, which tests read as the pane's label.
    diff_text: SharedString,
    _subscription: Option<Subscription>,
}

/// `revisionLabel`.
fn label(revision: &Revision) -> String {
    revision.revision.as_ref().map_or_else(
        || revision.name.clone(),
        |number| format!("Revision {number}"),
    )
}

impl RevisionsState {
    fn new(window: &mut Window, cx: &mut Context<Inspector>) -> Self {
        let picker = cx.new(|cx| {
            SelectState::new(
                SearchableVec::new(Vec::<RevisionChoice>::new()),
                None,
                window,
                cx,
            )
        });
        let subscription = cx.subscribe_in(&picker, window, |this, _, event, window, cx| {
            let SelectEvent::Confirm(Some(chosen)) = event else {
                return;
            };
            if let Some(state) = this.revisions_state() {
                let name = state
                    .find(Some(chosen.as_ref()))
                    .map(|revision| revision.name.clone());
                if name.is_some() && name != state.comparison {
                    state.comparison = name;
                    state.reconcile(window, cx);
                    cx.notify();
                }
            }
        });
        Self {
            load: Query::default(),
            scroll: ScrollHandle::new(),
            selected: None,
            comparison: None,
            picker: Some(picker),
            diff: Vec::new(),
            diff_text: SharedString::default(),
            _subscription: Some(subscription),
        }
    }

    fn find(&self, name: Option<&str>) -> Option<&Revision> {
        self.load
            .data()?
            .rows
            .iter()
            .find(|revision| Some(revision.name.as_str()) == name)
    }

    /// `reconcileRevisionSelection`, then the comparison options and diff.
    fn reconcile(&mut self, window: &mut Window, cx: &mut Context<Inspector>) {
        let Some(history) = self.load.data() else {
            return;
        };
        let (selected, comparison) =
            history.selection(self.selected.as_deref(), self.comparison.as_deref());
        let revisions = &history.rows;
        let options: Vec<RevisionChoice> = revisions
            .iter()
            .filter(|revision| Some(&revision.name) != selected.as_ref())
            .map(|revision| RevisionChoice {
                name: revision.name.clone().into(),
                title: label(revision).into(),
            })
            .collect();
        let chosen = comparison.clone().map(SharedString::from);
        self.diff = match (
            self.find(selected.as_deref())
                .and_then(|row| row.comparison.as_deref()),
            self.find(comparison.as_deref())
                .and_then(|row| row.comparison.as_deref()),
        ) {
            (Some(selected), Some(comparison)) => {
                if history.rollout.is_some() {
                    unified_diff::revision_images(comparison, selected)
                } else {
                    unified_diff::compact(comparison, selected)
                }
            }
            _ => Vec::new(),
        };
        self.diff_text = self
            .diff
            .iter()
            .map(|line| line.text.as_ref())
            .collect::<Vec<_>>()
            .join("\n")
            .into();
        self.selected = selected;
        self.comparison = comparison;
        if let Some(picker) = &self.picker {
            picker.update(cx, |picker, cx| {
                picker.set_items(SearchableVec::new(options), window, cx);
                if let Some(chosen) = &chosen {
                    picker.set_selected_value(chosen, window, cx);
                }
            });
        }
    }
}

impl Inspector {
    fn revisions_state(&mut self) -> Option<&mut RevisionsState> {
        match &mut self.detail {
            Detail::Ready(detail) => detail.revisions.as_mut(),
            _ => None,
        }
    }

    /// Retry failures on reopen. Refresh StatefulSet status on every visit
    /// because the current and update revisions can change during a rollout.
    pub(super) fn open_revisions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let backend = self.backend.clone();
        let Detail::Ready(detail) = &mut self.detail else {
            return;
        };
        let stateful = detail.data.summary.kind == "StatefulSet";
        if detail.revisions.as_ref().is_some_and(|state| {
            state.load.fetching() || (!stateful && state.load.data().is_some())
        }) {
            return;
        }
        let resource = detail.data.summary.clone();
        let read: crate::backend::Read<History> = if stateful {
            let read = self.timings.measure(
                "stateful_set_revisions",
                backend.stateful_set_revisions(resource),
            );
            Box::pin(async move { read.await.map(History::from) })
        } else {
            let read = self.timings.measure(
                "deployment_revisions",
                backend.deployment_revisions(resource),
            );
            Box::pin(async move { read.await.map(History::from) })
        };
        let task = cx.spawn_in(window, async move |this, cx| {
            let result = read.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if let Some(state) = this.revisions_state() {
                    let refreshed = result.is_ok();
                    state.load.settle(result.map_err(|error| error.kind));
                    if refreshed {
                        state.reconcile(window, cx);
                    }
                }
                cx.notify();
            });
        });
        let state = detail
            .revisions
            .get_or_insert_with(|| RevisionsState::new(window, cx));
        state.load.clear_failure();
        state.load.start(task);
    }
}

fn note(text: &str) -> Div {
    ui::sm(text.to_owned()).p(px(16.))
}

fn revision_button(
    revision: &Revision,
    selected: bool,
    cx: &mut Context<Inspector>,
) -> ObservedElement<Stateful<Div>> {
    let text = label(revision);
    let name = revision.name.clone();
    div()
        .id(SharedString::from(format!("revision:{text}")))
        .test_support()
        .aria_label(text.clone())
        .flex_none()
        .cursor_pointer()
        .w_full()
        .p(px(12.))
        .rounded(px(8.))
        .border_1()
        .border_color(if selected {
            Tokens::primary()
        } else {
            Tokens::border()
        })
        .when(selected, |button| {
            button.bg(Tokens::primary().opacity(0.05))
        })
        .when(!selected, |button| {
            button.hover(|button| button.bg(Tokens::muted().opacity(0.5)))
        })
        .child(ui::medium(ui::sm(text)))
        .child(
            ui::muted(ui::xs(
                revision
                    .description
                    .clone()
                    .unwrap_or_else(|| revision.name.clone()),
            ))
            .mt(px(4.))
            .truncate(),
        )
        .when_some(revision.created_at.clone(), |button, date| {
            button.child(ui::muted(ui::xs(date)).mt(px(4.)).truncate())
        })
        .on_click(cx.listener(move |this, _, window, cx| {
            if let Some(state) = this.revisions_state()
                && state.selected.as_ref() != Some(&name)
            {
                state.selected = Some(name.clone());
                state.reconcile(window, cx);
                cx.notify();
            }
        }))
}

/// Image digests need the whole line, including the suffix, in a narrow inspector.
fn image_diff(lines: &[DiffLine]) -> Div {
    div()
        .w_full()
        .p(px(12.))
        .font_family(MONO)
        .text_size(px(12.))
        .line_height(px(20.))
        .children(lines.iter().enumerate().map(|(index, line)| {
            let (background, foreground) = diff_colors(line.kind);
            div()
                .id(("revision-image-line", index))
                .test_support()
                .aria_label(line.text.clone())
                .w_full()
                .min_h(px(20.))
                .bg(background)
                .text_color(foreground)
                .child(line.text.clone())
        }))
}

pub(super) fn revisions_tab(
    detail: &ResourceDetail,
    width: f32,
    loading: &super::loading::LoadingDelays,
    cx: &mut Context<Inspector>,
) -> AnyElement {
    let Some(state) = detail.revisions.as_ref() else {
        return div().into_any_element();
    };
    let phase = loading.phase("revisions", state.load.pending());
    let kind = detail.data.summary.kind.as_str();
    let stateful = kind == "StatefulSet";
    let history = match state.load.settled() {
        // DeploymentRevisionsTab.svelte checks the loading state first.
        _ if phase.shown() => {
            return ui::muted(note(&format!("Loading {kind} revisions…"))).into_any_element();
        }
        _ if !phase.ready() => return div().into_any_element(),
        None => return div().into_any_element(),
        Some(Err(error)) => {
            let message = if stateful && *error == AppErrorKind::Forbidden {
                "Permission denied to get StatefulSets.".to_owned()
            } else {
                format!("Unable to load {kind} revisions.")
            };
            return note(&message)
                .id("revisions-error")
                .test_support()
                .text_color(Tokens::destructive())
                .into_any_element();
        }
        Some(Ok(history)) => history,
    };
    let revisions = &history.rows;
    let body = div()
        .when(state.load.refresh_error().is_some(), |body| {
            body.child(
                note(&format!(
                    "Unable to refresh {kind} revisions. Showing the last loaded history."
                ))
                .text_color(Tokens::destructive()),
            )
        })
        .when_some(history.rollout.as_ref(), |body, rollout| {
            let status = rollout.status();
            body.child(
                note(&status)
                    .id("revision-status")
                    .test_support()
                    .aria_label(status),
            )
        })
        .when(history.truncated, |body| {
            body.child(ui::muted(note(
                "Partial history. More ControllerRevisions may exist.",
            )))
        });
    if history.forbidden {
        return body
            .child(
                note("Permission denied to list ControllerRevisions.")
                    .id("revision-forbidden")
                    .test_support()
                    .text_color(Tokens::destructive()),
            )
            .into_any_element();
    }
    if revisions.is_empty() {
        let message = if stateful {
            "No owned ControllerRevisions were found."
        } else {
            "No controller-owned ReplicaSet revisions were found."
        };
        return body
            .child(
                ui::muted(note(message))
                    .id("revisions-empty")
                    .test_support(),
            )
            .into_any_element();
    }
    let selected = state.find(state.selected.as_deref());
    let comparison = state.find(state.comparison.as_deref());
    let stacked = width < 608.;
    let pane = div()
        .when_else(
            stacked,
            |pane| pane.w_full().flex_none(),
            |pane| pane.flex_1(),
        )
        .min_w_0()
        .rounded(px(8.))
        .border_1()
        .border_color(Tokens::border());
    let pane = match (selected, comparison, &state.picker) {
        (Some(row), _, _) if stateful && revisions.len() == 1 => {
            pane.child(ui::muted(note("Container images"))).child(note(
                row.comparison
                    .as_deref()
                    .unwrap_or("Image summary unavailable."),
            ))
        }
        _ if revisions.len() == 1 => pane.child(ui::muted(note(
            "Only one revision is available; there is no other pod template to compare.",
        ))),
        (Some(selected), Some(comparison), Some(picker)) => pane
            .child(
                div()
                    .id("revision-header")
                    .test_support()
                    .aria_label(format!(
                        "{} compared with {}",
                        label(selected),
                        label(comparison)
                    ))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .px(px(12.))
                    .py(px(8.))
                    .border_b_1()
                    .border_color(Tokens::border())
                    .child(ui::medium(ui::sm(label(selected))))
                    .child(ui::muted(ui::sm("compared with")))
                    .child(
                        Select::new(picker)
                            .id("revision-comparison")
                            // `h-8 w-44`, which the web capture renders 28px tall;
                            // the wrapped row shrinks it to the pane.
                            .h(px(28.))
                            .text_xs()
                            .w(px(176.))
                            .max_w_full(),
                    ),
            )
            .when(stateful, |pane| {
                pane.child(ui::muted(note("Container images")))
            })
            .child(
                if stateful && (selected.comparison.is_none() || comparison.comparison.is_none()) {
                    note("Image summary unavailable for one or both revisions.").into_any_element()
                } else if stateful && selected.comparison == comparison.comparison {
                    note("No image changes.").into_any_element()
                } else {
                    div()
                        .id("revision-diff")
                        .test_support()
                        .aria_label(state.diff_text.clone())
                        .when_else(
                            stateful,
                            |pane| pane.child(image_diff(&state.diff)),
                            |pane| pane.child(diff_pre("revision-diff-lines", &state.diff)),
                        )
                        .into_any_element()
                },
            ),
        _ => pane,
    };
    body.child(
        div()
            .flex()
            .when(stacked, |layout| layout.flex_col())
            .items_start()
            .gap(px(12.))
            .p(px(4.))
            .child(
                div()
                    .id("revision-list")
                    .when_else(
                        stacked,
                        |list| {
                            let scroll = state.scroll.clone();
                            list.w_full()
                                .max_h(px(208.))
                                .overflow_y_scroll()
                                .track_scroll(&scroll)
                                .on_scroll(move |event, window, cx| {
                                    // GPUI applies the delta before bubbling but clamps only at layout.
                                    let mut offset = scroll.offset();
                                    let min = -scroll.max_offset().y;
                                    let delta = event.delta.pixel_delta(window.line_height()).y;
                                    let before = (offset.y - delta).clamp(min, px(0.));
                                    offset.y = offset.y.clamp(min, px(0.));
                                    scroll.set_offset(offset);
                                    if offset.y != before {
                                        cx.stop_propagation();
                                    }
                                })
                        },
                        |list| list.w(px(240.)),
                    )
                    .test_support()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .children(revisions.iter().map(|revision| {
                        let active =
                            selected.is_some_and(|selected| selected.name == revision.name);
                        revision_button(revision, active, cx)
                    })),
            )
            .child(pane),
    )
    .into_any_element()
}
