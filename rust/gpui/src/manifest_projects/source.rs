//! The "Source" region: one project file with its line numbers, what reads it, and its edit. A
//! diagnostic, an origin or an owner opens it at a line.

use super::super::Inspector;
use super::super::controls::{Variant, button};
use super::super::delivery_ui as dui;
use super::super::windowed::Windowed;
use super::conceal::{Lines, conceal};
use super::toolbar::{action, note, region};
use super::{Project, text};
use crate::targets::TestSupportExt;
use crate::theme::{MONO, Palette, Tokens};
use crate::ui;
use gpui_kit::component::input::{
    Editor, EditorState, InputEvent, LineDecoration, LineDecorationCollection,
    LineDecorationProvider, Position,
};
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, KeyDownEvent, Pixels, ScrollHandle, SharedString,
    Subscription, Window, div, point, prelude::*, px,
};
use kubecove_lib::models::{ManifestProjectInspection, ManifestReference, ManifestReferenceState};
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

const LINE: f32 = 18.;
const HEIGHT: f32 = 360.;
/// Lines above the one that hidden text opens at.
const LEAD: usize = 4;
/// The advance of a 12px mono glyph, rounded up, for the width of the longest line.
const GLYPH: f32 = 7.3;
const GUTTER: f32 = 56.;

const WITHHELD: &str = "This file can hold secret values, so its content is not shown.";
const ON_DISK: &str = "Edits stay in this draft. Your files on disk do not change.";

/// The open file.
pub(super) struct Pane {
    pub(super) path: String,
    /// The line it was opened at, which stays marked until the text changes.
    pub(super) line: Option<u32>,
    body: Body,
    /// Why the draft cannot be previewed.
    pub(super) error: Option<String>,
}

enum Body {
    Editor {
        editor: Entity<EditorState>,
        mark: LineDecorationCollection,
        /// The editor can only scroll once it was painted.
        jump: bool,
        _changed: Subscription,
    },
    /// Likely secret values are hidden, so the text cannot be edited.
    Concealed { lines: Lines, scroll: ScrollHandle },
}

struct Mark(usize);

impl LineDecorationProvider for Mark {
    fn line_decorations(&self, rows: Range<usize>, _: &App) -> Vec<LineDecoration> {
        rows.contains(&self.0)
            .then(|| LineDecoration::new(self.0).with_background(Palette::amber500(0.15)))
            .into_iter()
            .collect()
    }
}

struct NoMark;

impl LineDecorationProvider for NoMark {
    fn line_decorations(&self, _: Range<usize>, _: &App) -> Vec<LineDecoration> {
        Vec::new()
    }
}

fn is_yaml(path: &str) -> bool {
    let path = path.to_ascii_lowercase();
    path.ends_with(".yaml") || path.ends_with(".yml") || path.ends_with("kustomization")
}

impl Pane {
    fn editor(
        path: &str,
        line: Option<u32>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Inspector>,
    ) -> Self {
        let state = cx.new(|cx| {
            let editor = EditorState::new(window, cx).line_number(true);
            let editor = if is_yaml(path) {
                editor.language("yaml")
            } else {
                editor
            };
            editor.default_value(text.to_owned())
        });
        // The file can be shorter by now.
        let last = text.lines().count().saturating_sub(1);
        let row = line.map(|line| (line as usize).saturating_sub(1).min(last));
        let provider: Rc<dyn LineDecorationProvider> = match row {
            Some(row) => Rc::new(Mark(row)),
            None => Rc::new(NoMark),
        };
        let mark = state.update(cx, |state, cx| {
            state.create_line_decorations_collection(provider, cx)
        });
        let changed = cx.subscribe(&state, |this, editor, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                let text = editor.read(cx).value();
                this.edit_manifest_source(&text, cx);
            }
        });
        Self {
            path: path.to_owned(),
            line,
            body: Body::Editor {
                editor: state,
                mark,
                jump: line.is_some(),
                _changed: changed,
            },
            error: None,
        }
    }

    fn concealed(path: &str, line: Option<u32>, lines: Lines) -> Self {
        let scroll = ScrollHandle::new();
        if let Some(line) = line {
            let above = (line as usize).saturating_sub(LEAD + 1);
            scroll.set_offset(point(Pixels::ZERO, px(-(above as f32 * LINE))));
        }
        Self {
            path: path.to_owned(),
            line,
            body: Body::Concealed { lines, scroll },
            error: None,
        }
    }

    /// Moves a new editor to its line after its first paint.
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Inspector>) {
        let (Some(line), Body::Editor { editor, jump, .. }) = (self.line, &mut self.body) else {
            return;
        };
        if !*jump {
            return;
        }
        if editor.read(cx).text_bounds().is_none() {
            cx.on_next_frame(window, |_, _, cx| cx.notify());
            return;
        }
        *jump = false;
        editor.update(cx, |editor, cx| {
            let line = Position::new(line.saturating_sub(1), 0);
            editor.set_cursor_position(line, window, cx);
        });
    }
}

impl Project {
    /// Opens a file of the project. Values that are likely secret stay hidden until `reveal`.
    pub(super) fn open_file(
        &mut self,
        path: &str,
        line: Option<u32>,
        reveal: bool,
        window: &mut Window,
        cx: &mut Context<Inspector>,
    ) {
        let Some(text) = self.draft.text(path) else {
            return;
        };
        let role = self.inspection.data().and_then(|inspection| {
            let mut files = inspection.files.iter();
            Some(files.find(|file| file.path == path)?.role)
        });
        // The user already saw the text that they edited.
        let shown = reveal || self.draft.changed(path);
        self.pane = Some(match conceal(path, text, role) {
            Lines::Shown { hidden: false, .. } => Pane::editor(path, line, text, window, cx),
            _ if shown => Pane::editor(path, line, text, window, cx),
            lines => Pane::concealed(path, line, lines),
        });
    }

    pub(super) fn sync_pane(&mut self, window: &mut Window, cx: &mut Context<Inspector>) {
        if let Some(pane) = &mut self.pane {
            pane.sync(window, cx);
        }
    }
}

impl Inspector {
    pub(super) fn open_manifest_source(
        &mut self,
        path: &str,
        line: Option<u32>,
        reveal: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(project) = &mut self.manifest_projects.project {
            project.open_file(path, line, reveal, window, cx);
            // The region is at the top of the page, and the pressed row can be far below.
            self.page_scroll.set_offset(Default::default());
            cx.notify();
        }
    }

    /// Shows the open file as it is now, after its text changed outside the editor.
    pub(super) fn refresh_manifest_source(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(project) = &mut self.manifest_projects.project else {
            return;
        };
        let Some(pane) = project.pane.take() else {
            return;
        };
        let editing = matches!(pane.body, Body::Editor { .. });
        project.open_file(&pane.path, None, editing, window, cx);
        cx.notify();
    }

    fn edit_manifest_source(&mut self, text: &str, cx: &mut Context<Self>) {
        let Some(project) = &mut self.manifest_projects.project else {
            return;
        };
        let Some(pane) = &mut project.pane else {
            return;
        };
        project.draft.edit(&pane.path, text);
        pane.line = None;
        pane.error = None;
        if let Body::Editor { mark, .. } = &pane.body {
            mark.clear(cx);
        }
        cx.notify();
    }

    fn discard_manifest_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(project) = &mut self.manifest_projects.project
            && let Some(pane) = &project.pane
        {
            project.draft.discard(&pane.path);
            self.refresh_manifest_source(window, cx);
        }
    }

    pub(super) fn close_manifest_source(&mut self, cx: &mut Context<Self>) {
        if let Some(project) = &mut self.manifest_projects.project {
            project.pane = None;
            cx.notify();
        }
    }

    pub(super) fn manifest_source(
        &self,
        project: &Project,
        inspection: Option<&ManifestProjectInspection>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let pane = project.pane.as_ref()?;
        let place = text::place(&pane.path, pane.line);
        let hidden = matches!(pane.body, Body::Concealed { .. });
        let nothing = (!project.draft.pending()).then_some("There is no new edit to preview.");
        let head = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .child(
                ui::xs(pane.path.clone())
                    .font_family(MONO)
                    .flex_1()
                    .min_w(px(160.))
                    .id("manifest-source-path")
                    .test_support()
                    .aria_label(place),
            )
            .children(project.draft.changed(&pane.path).then(|| {
                action(
                    "manifest-source-discard",
                    "Discard edit",
                    "Discard edit",
                    Variant::Ghost,
                    None,
                    |this, window, cx| this.discard_manifest_edit(window, cx),
                    cx,
                )
            }))
            .children(hidden.then(|| {
                let (path, line) = (pane.path.clone(), pane.line);
                action(
                    "manifest-source-reveal",
                    "Show values and edit",
                    "Show values and edit",
                    Variant::Outline,
                    None,
                    move |this, window, cx| {
                        this.open_manifest_source(&path, line, true, window, cx);
                    },
                    cx,
                )
            }))
            .child(action(
                "manifest-draft-preview",
                "Preview draft",
                "Preview draft",
                Variant::Default,
                nothing,
                |this, _, cx| this.preview_manifest_draft(cx),
                cx,
            ))
            .child(action(
                "manifest-source-close",
                "Close",
                "Close source",
                Variant::Ghost,
                None,
                |this, _, cx| this.close_manifest_source(cx),
                cx,
            ));
        let mut children = vec![head.into_any_element()];
        children.extend(inspection.map(|inspection| readers(&pane.path, inspection)));
        children.extend(inspection.into_iter().flat_map(|inspection| {
            let references = inspection.references.iter().enumerate();
            references
                .filter(|(_, item)| {
                    item.from.path == pane.path && item.state != ManifestReferenceState::Resolved
                })
                .map(|(index, item)| reference(index, item))
        }));
        children.push(pane.content());
        children.extend(pane.error.clone().map(|error| {
            ui::xs(error.clone())
                .text_color(Tokens::destructive())
                .id("manifest-source-error")
                .test_support()
                .role(gpui_kit::Role::Alert)
                .aria_label(error)
                .into_any_element()
        }));
        children.push(note("manifest-source-note", ON_DISK));
        Some(region("manifest-source", "Source", children))
    }
}

impl Pane {
    fn content(&self) -> AnyElement {
        match &self.body {
            Body::Editor { editor, .. } => div()
                .id("manifest-editor")
                .test_support()
                // Tab indents, so Escape is the keyboard's way out.
                .on_key_down(|event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" {
                        window.focus_next(cx);
                        cx.stop_propagation();
                    }
                })
                .h(px(HEIGHT))
                .rounded(px(8.))
                .border_1()
                .border_color(Tokens::border())
                .overflow_hidden()
                .child(
                    Editor::new(editor)
                        .aria_label(format!("Source of {}", self.path))
                        .size_full(),
                )
                .into_any_element(),
            Body::Concealed { lines, scroll } => match lines {
                Lines::Withheld => note("manifest-source-withheld", WITHHELD),
                Lines::Shown { lines, .. } => div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(note("manifest-source-hidden", text::VALUES_HIDDEN))
                    .child(rows(lines, self.line, scroll))
                    .into_any_element(),
            },
        }
    }
}

/// Everything that reads the file, so a shared one names all its users before it changes.
fn readers(path: &str, inspection: &ManifestProjectInspection) -> AnyElement {
    let file = inspection.files.iter().find(|file| file.path == path);
    let users = file.map_or(&[][..], |file| &file.used_by);
    div()
        .flex()
        .flex_wrap()
        .gap_x(px(12.))
        .gap_y(px(2.))
        .children(users.iter().enumerate().map(|(index, user)| {
            let text = format!("Read by: {}", text::reader(user, &inspection.entries));
            ui::muted(ui::xs(text.clone()))
                .id(SharedString::from(format!("manifest-reader:{index}")))
                .test_support()
                .aria_label(text)
        }))
        .into_any_element()
}

/// A reference of the open file that does not work.
fn reference(index: usize, item: &ManifestReference) -> AnyElement {
    let state = match item.state {
        ManifestReferenceState::Refused => "Refused",
        ManifestReferenceState::Missing | ManifestReferenceState::Resolved => "Missing",
    };
    let label = format!("{}: {}", item.field, item.target);
    div()
        .id(SharedString::from(format!("manifest-reference:{index}")))
        .test_support()
        .aria_label(label.clone())
        .aria_description(match &item.reason {
            Some(reason) => format!("{state}. {reason}"),
            None => state.to_owned(),
        })
        .flex()
        .flex_wrap()
        .items_center()
        .gap(px(8.))
        .child(dui::tinted_badge(ui::Tone::Warning, state))
        .child(ui::xs(label).min_w_0())
        .children(item.reason.clone().map(|reason| ui::muted(ui::xs(reason))))
        .into_any_element()
}

fn rows(lines: &Arc<[SharedString]>, marked: Option<u32>, scroll: &ScrollHandle) -> AnyElement {
    let longest = lines.iter().map(|line| line.chars().count()).max();
    let width = GUTTER + longest.unwrap_or_default() as f32 * GLYPH + 24.;
    let marked = marked.map(|line| line as usize);
    let rows = lines.clone();
    div()
        .id("manifest-source-lines")
        .test_support()
        .aria_label(lines.join("\n"))
        .max_h(px(HEIGHT))
        .overflow_scroll()
        .track_scroll(scroll)
        .rounded(px(8.))
        .border_1()
        .border_color(Tokens::border())
        .font_family(MONO)
        .text_size(px(12.))
        .line_height(px(LINE))
        .child(
            Windowed::uniform_rows(lines.len(), LINE, move |index, _, _| {
                let number = index + 1;
                div()
                    .flex()
                    .h(px(LINE))
                    .whitespace_nowrap()
                    .when(marked == Some(number), |row| {
                        row.bg(Palette::amber500(0.15))
                    })
                    .child(
                        ui::muted(div())
                            .flex_none()
                            .w(px(GUTTER))
                            .pr(px(12.))
                            .text_right()
                            .child(number.to_string()),
                    )
                    .child(div().flex_none().child(rows[index].clone()))
                    .into_any_element()
            })
            .min_w(px(width)),
        )
        .into_any_element()
}

/// Read-only YAML that the backend already redacted.
pub(super) fn code_block(id: String, label: String, lines: &Arc<[SharedString]>) -> AnyElement {
    let rows = lines.clone();
    div()
        .id(SharedString::from(id))
        .test_support()
        .aria_label(label)
        .aria_description(lines.join("\n"))
        .max_h(px(280.))
        .overflow_y_scroll()
        .rounded(px(8.))
        .border_1()
        .border_color(Tokens::border())
        .p(px(8.))
        .font_family(MONO)
        .text_size(px(12.))
        .line_height(px(LINE))
        .child(Windowed::uniform_rows(
            lines.len(),
            LINE,
            move |index, _, _| {
                div()
                    .h(px(LINE))
                    .truncate()
                    .child(rows[index].clone())
                    .into_any_element()
            },
        ))
        .into_any_element()
}

/// `path:line` as a button when the project holds the file, else as text.
pub(super) fn origin_link(
    project: &Project,
    id: impl Into<SharedString>,
    path: &str,
    line: Option<u32>,
    cx: &mut Context<Inspector>,
) -> AnyElement {
    let id: SharedString = id.into();
    let place = text::place(path, line);
    if !project.draft.has(path) {
        return note(id, place);
    }
    let path = path.to_owned();
    // A path has no spaces to wrap at, so the button shrinks and truncates.
    button(Variant::Ghost, 24., false)
        .flex_shrink_1()
        .min_w_0()
        .max_w_full()
        .id(id)
        .test_support()
        .role(gpui_kit::Role::Button)
        .aria_label(place.clone())
        .child(ui::icon(
            "file-code-corner",
            12.,
            Tokens::muted_foreground(),
        ))
        .child(div().min_w_0().truncate().font_family(MONO).child(place))
        .on_click(cx.listener(move |this, _, window, cx| {
            this.open_manifest_source(&path, line, false, window, cx);
        }))
        .into_any_element()
}
