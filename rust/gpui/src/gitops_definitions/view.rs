//! The content of the "Definition draft" dialog: where to change the definition, its fields and
//! YAML or the two ways to retire it, the preview, and the buttons that stay at the end.
//! `DefinitionDialog.svelte`.

use super::draft::{DraftEvent, DraftView, Export, FileDraft, Load, PreviewState};
use super::form::{self, Field, FieldType};
use super::model;
use super::parts::{column, failure, frame, group, issue_color, line, note, reading, row};
use super::preview_view::preview_view;
use crate::focus_reveal::RevealFocusExt as _;
use crate::inspector::controls::{Variant, button};
use crate::targets::TestSupportExt;
use crate::theme::{Palette, Tokens};
use crate::ui;
use gpui_kit::accesskit::Toggled;
use gpui_kit::base::A11yDisabledExt;
use gpui_kit::component::input::{Editor, Input};
use gpui_kit::{
    AnyElement, ClickEvent, Context, Div, KeyDownEvent, Role, SharedString, Window, div,
    prelude::*, px,
};
use kubecove_lib::models::{DefinitionIssue, DefinitionRetirementMode};

const DRAFTED: &str = "You can still draft and export a change here. KubeCove does not apply it.";
const LIVE_CHANGED: &str = "The live definition changed after this draft was started. Check the differences in the preview, or discard the draft to start from the live one.";

/// The box or dot of a control that is on or off.
fn mark(on: bool, round: bool) -> Div {
    let mark = div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(14.))
        .rounded(px(if round { 7. } else { 3. }))
        .border_1()
        .border_color(if on {
            Tokens::primary()
        } else {
            Tokens::border()
        });
    match (on, round) {
        (false, _) => mark,
        (true, true) => mark.child(div().size(px(6.)).rounded(px(3.)).bg(Tokens::primary())),
        (true, false) => {
            mark.bg(Tokens::primary())
                .child(ui::icon("check", 10., Tokens::primary_foreground()))
        }
    }
}

type Change = Box<dyn Fn(&mut DraftView, &mut Window, &mut Context<DraftView>)>;

/// A check box, or one choice of a group, with its label.
fn choice(
    id: String,
    label: &'static str,
    (on, role): (bool, Role),
    change: Change,
    cx: &mut Context<DraftView>,
) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .min_h(px(28.))
        .px(px(4.))
        .rounded(px(6.))
        .border_1()
        .border_color(gpui_kit::transparent_black())
        .cursor_pointer()
        .id(SharedString::from(id))
        .test_support()
        .role(role)
        .aria_label(label)
        .aria_toggled(if on { Toggled::True } else { Toggled::False })
        .aria_description(if on { "checked" } else { "unchecked" })
        .focus_visible(|style| style.border_color(Tokens::ring()))
        .child(mark(on, role == Role::RadioButton))
        .child(ui::xs(label))
        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| change(this, window, cx)))
        .into_any_element()
}

struct Action {
    id: &'static str,
    label: SharedString,
    icon: Option<&'static str>,
    variant: Variant,
    enabled: bool,
}

impl Action {
    fn new(id: &'static str, label: impl Into<SharedString>, variant: Variant) -> Self {
        Self {
            id,
            label: label.into(),
            icon: None,
            variant,
            enabled: true,
        }
    }

    fn icon(self, icon: &'static str) -> Self {
        Self {
            icon: Some(icon),
            ..self
        }
    }

    fn enabled(self, enabled: bool) -> Self {
        Self { enabled, ..self }
    }

    /// `takes_focus` is for a button that its own step removes. The dialog then has the focus, so
    /// the next Tab starts inside it.
    fn render(
        self,
        takes_focus: bool,
        run: impl Fn(&mut DraftView, &mut Window, &mut Context<DraftView>) + 'static,
        cx: &mut Context<DraftView>,
    ) -> AnyElement {
        let enabled = self.enabled;
        button(self.variant, 28., !enabled)
            .id(self.id)
            .test_support()
            .role(Role::Button)
            .aria_label(self.label.clone())
            .children(
                self.icon
                    .map(|icon| ui::icon(icon, 12., Tokens::foreground())),
            )
            .child(self.label)
            .when(enabled, |button| {
                button.on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    if takes_focus {
                        this.focus.focus(window, cx);
                    }
                    run(this, window, cx);
                }))
            })
            .a11y_disabled(!enabled)
            .into_any_element()
    }
}

impl DraftView {
    fn heading(&self, cx: &mut Context<Self>) -> Div {
        let subject = if matches!(self.load, Load::Ready) {
            let provider = self
                .provider
                .map(|provider| format!(" · {}", model::provider_label(provider)))
                .unwrap_or_default();
            format!("{}{provider} · {}.", self.title(cx), self.scope.context)
        } else {
            format!("{}.", self.scope.context)
        };
        column(4.)
            .flex_none()
            .child(ui::heading("Definition draft", 14., 20.))
            .child(note(
                "definition-subject",
                format!("{subject} A draft changes nothing until you review and apply it."),
            ))
    }

    fn route_view(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        const TITLE: &str = "Where to change it";
        let route = self.current_route()?;
        let direct = model::is_direct(Some(route));
        // A kind without details here is only named.
        let parent = route
            .parent
            .clone()
            .filter(|parent| model::parent_resource(parent, &self.scope.context).is_some());
        let open = parent.map(|parent| {
            let label = format!("Open {}", model::object_title(&parent));
            div().flex().child(
                Action::new("definition-open-parent", label, Variant::Outline)
                    .icon("external-link")
                    .render(
                        false,
                        move |_, _, cx| cx.emit(DraftEvent::OpenParent(parent.clone())),
                        cx,
                    ),
            )
        });
        let source = route.source.as_ref().map(|source| {
            line(
                "definition-route-source",
                format!("Source: {source}"),
                Tokens::foreground(),
                Role::Note,
            )
        });
        let body = frame(!direct)
            .child(ui::semibold(ui::xs(TITLE)))
            .child(line(
                "definition-route-message",
                route.message.clone(),
                Tokens::foreground(),
                Role::Note,
            ))
            .children(source)
            .when(!direct && !self.files.is_empty(), |body| {
                body.child(note("definition-route-export", DRAFTED))
            })
            .children(open);
        Some(group("definition-route", TITLE, body))
    }

    fn retirement_view(
        &self,
        chosen: Option<DefinitionRetirementMode>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let title = format!("Retire {}", self.title(cx));
        let modes = [
            (DefinitionRetirementMode::Cascade, "cascade"),
            (DefinitionRetirementMode::Orphan, "orphan"),
        ]
        .map(|(mode, id)| {
            choice(
                format!("definition-retire-mode:{id}"),
                model::mode_label(mode),
                (chosen == Some(mode), Role::RadioButton),
                Box::new(move |this, _, cx| this.retire(Some(Some(mode)), cx)),
                cx,
            )
        });
        let body = frame(false)
            .child(ui::semibold(ui::xs(title.clone())))
            .children(modes)
            .child(note(
                "definition-retire-note",
                "The preview compares both ways before anything is deleted.",
            ));
        group("definition-retirement", &title, body)
    }

    fn field_view(
        &self,
        file: &FileDraft,
        field: &Field,
        issue: Option<&DefinitionIssue>,
        cx: &mut Context<Self>,
    ) -> Div {
        let id = field.id;
        let refused = (file.refused == Some(id)).then_some("Change this in the YAML.");
        let local = file
            .touched
            .contains(id)
            .then(|| form::local_error(field))
            .flatten();
        let said = refused
            .or(local)
            .map(|text| (text.to_owned(), true))
            .or_else(|| issue.map(|issue| (issue.message.clone(), model::is_error(issue))));
        let control = match field.kind {
            FieldType::Text | FieldType::Duration => column(4.)
                .child(ui::muted(ui::xs(field.label)))
                .children(file.inputs.get(id).map(|input| {
                    Input::new(input)
                        .id(SharedString::from(format!("definition-field:{id}")))
                        .aria_label(field.label)
                        .h(px(28.))
                        .text_xs()
                })),
            FieldType::Check | FieldType::Present => {
                let on = !field.checked;
                let field = field.clone();
                column(4.).child(choice(
                    format!("definition-field:{id}"),
                    field.label,
                    (field.checked, Role::CheckBox),
                    Box::new(move |this, window, cx| this.write_check(&field, on, window, cx)),
                    cx,
                ))
            }
            FieldType::Select(options) => {
                let choices = options.iter().map(|option| {
                    let option = *option;
                    choice(
                        format!("definition-field:{id}:{option}"),
                        option,
                        (field.value == option, Role::RadioButton),
                        Box::new(move |this, window, cx| {
                            this.write_choice(id, option, window, cx);
                        }),
                        cx,
                    )
                });
                let choices: Vec<_> = choices.collect();
                column(4.)
                    .child(ui::muted(ui::xs(field.label)))
                    .child(group(
                        format!("definition-field:{id}"),
                        field.label,
                        row(4.).children(choices),
                    ))
            }
        };
        control
            .flex_1()
            .min_w(px(180.))
            .children(said.map(|(text, error)| {
                line(
                    format!("definition-field-issue:{id}"),
                    text,
                    issue_color(error),
                    Role::Note,
                )
            }))
    }

    fn fields_view(&self, file: &FileDraft, cx: &mut Context<Self>) -> Div {
        let form = match &file.form {
            Ok(form) => form,
            Err(reason) => {
                return column(0.).child(note("definition-no-fields", reason.clone()));
            }
        };
        let issues = self.issues();
        let mut groups = column(16.);
        for (title, fields) in &form.groups {
            if fields.is_empty() {
                continue;
            }
            let mut controls = div().flex().flex_wrap().gap(px(12.)).min_w_0();
            for field in fields {
                controls = controls.child(self.field_view(file, field, issues.get(field.id), cx));
            }
            groups = groups.child(group(
                format!("definition-fields:{title}"),
                title,
                column(8.)
                    .child(ui::semibold(ui::xs(*title)))
                    .child(controls),
            ));
        }
        groups.children(form.note.map(|text| note("definition-fields-note", text)))
    }

    fn tabs(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id("definition-files")
            .test_support()
            .role(Role::TabList)
            .aria_label("Files")
            .flex()
            .flex_wrap()
            .gap(px(4.))
            .children(self.files.iter().enumerate().map(|(index, file)| {
                let active = index == self.active;
                let variant = if active {
                    Variant::Secondary
                } else {
                    Variant::Ghost
                };
                button(variant, 24., false)
                    .id(SharedString::from(format!("definition-file:{index}")))
                    .test_support()
                    .role(Role::Tab)
                    .aria_label(file.path.clone())
                    .aria_selected(active)
                    .child(file.path.clone())
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.select_file(index, cx);
                    }))
            }))
            .into_any_element()
    }

    fn editor_view(&self, cx: &mut Context<Self>) -> Option<Div> {
        let file = self.files.get(self.active)?;
        let editor = div()
            .id("definition-yaml")
            .test_support()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(320.))
            .h(px(320.))
            // Tab indents, so Escape is the keyboard's way out of the editor.
            .on_key_down(|event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    window.focus_next(cx);
                    cx.stop_propagation();
                }
            })
            .child(
                Editor::new(&file.editor)
                    .aria_label("Definition YAML")
                    .size_full(),
            );
        Some(
            column(12.).child(self.tabs(cx)).child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_start()
                    .gap(px(16.))
                    .min_w_0()
                    .child(self.fields_view(file, cx).flex_1().min_w(px(320.)))
                    .child(editor),
            ),
        )
    }

    fn server_view(&self, cx: &mut Context<Self>) -> Option<Div> {
        let on = self.use_server;
        self.server_offered().then(|| {
            row(8.)
                .child(choice(
                    "definition-use-server".to_owned(),
                    "Use the connected Argo CD server",
                    (on, Role::CheckBox),
                    Box::new(move |this, _, cx| this.set_server(!on, cx)),
                    cx,
                ))
                .child(note(
                    "definition-server-note",
                    "It gets this draft to run its generators.",
                ))
        })
    }

    fn body(&self, cx: &mut Context<Self>) -> Div {
        let body = column(16.);
        match &self.load {
            Load::Reading { .. } => {
                return body.child(reading("definition-reading", "Reading the definition"));
            }
            Load::Failed(error) => {
                let retry = Action::new("definition-retry", "Retry", Variant::Outline).render(
                    true,
                    |this, window, cx| this.read_live(window, cx),
                    cx,
                );
                let text = format!("The definition could not be read. {error}");
                return body.child(failure("definition-load-error", text).child(retry));
            }
            Load::Ready => {}
        }
        let unsupported = self.unsupported.as_ref().map(|reason| {
            line(
                "definition-unsupported",
                reason.clone(),
                Tokens::foreground(),
                Role::Note,
            )
        });
        let body = body
            .children(self.route_view(cx))
            .children(unsupported)
            .when(self.live_changed, |body| {
                body.child(frame(true).child(line(
                    "definition-live-changed",
                    LIVE_CHANGED,
                    Palette::amber300(),
                    Role::Note,
                )))
            });
        let body = match &self.preview {
            PreviewState::None => body,
            PreviewState::Reading { .. } => body.child(reading(
                "definition-previewing",
                "Finding everything this draft reaches",
            )),
            PreviewState::Failed(error) => {
                body.child(failure("definition-preview-error", error.clone()))
            }
            PreviewState::Ready(preview) => body.child(preview_view(preview, self.server_hint())),
        };
        let body = match self.retirement {
            Some(chosen) => body.child(self.retirement_view(chosen, cx)),
            None => body.children(self.editor_view(cx)),
        };
        body.children(self.server_view(cx))
    }

    fn footer(&self, cx: &mut Context<Self>) -> Div {
        let preview = self.shown_preview().cloned();
        let direct = model::is_direct(self.current_route());
        let blocked = preview
            .as_ref()
            .filter(|_| direct)
            .and_then(|preview| model::blocked_reason(&preview.answer));
        let ready = matches!(self.load, Load::Ready);
        let usable = ready && self.unsupported.is_none();
        let retiring = self.retirement.is_some();

        let mut left = Vec::new();
        if ready && retiring {
            left.push(
                Action::new("definition-keep", "Back to the draft", Variant::Ghost).render(
                    true,
                    |this, _, cx| this.retire(None, cx),
                    cx,
                ),
            );
        } else if usable && self.target.is_some() {
            left.push(
                Action::new("definition-retire", "Retire", Variant::Ghost).render(
                    true,
                    |this, _, cx| this.retire(Some(None), cx),
                    cx,
                ),
            );
        }
        if ready && !retiring && self.edited(cx) {
            left.push(
                Action::new("definition-restore", "Discard changes", Variant::Ghost).render(
                    true,
                    |this, window, cx| this.restore(window, cx),
                    cx,
                ),
            );
        }

        let mut right = vec![
            Action::new("definition-close", "Close", Variant::Outline).render(
                false,
                |_, _, cx| cx.emit(DraftEvent::Close),
                cx,
            ),
        ];
        if usable {
            let variant = if preview.is_some() {
                Variant::Outline
            } else {
                Variant::Default
            };
            right.push(
                Action::new("definition-preview-button", "Preview", variant)
                    .enabled(self.can_preview())
                    .render(false, |this, _, cx| this.read_preview(cx), cx),
            );
        }
        if let Some(preview) = preview.filter(|_| usable) {
            if !preview.answer.files.is_empty() {
                right.push(
                    Action::new("definition-export", "Export YAML", Variant::Outline)
                        .icon("download")
                        .enabled(!matches!(self.export, Export::Writing { .. }))
                        .render(false, |this, _, cx| this.export_files(cx), cx),
                );
            }
            if direct {
                let (label, variant) = if retiring {
                    ("Review retirement", Variant::Destructive)
                } else {
                    ("Review direct change", Variant::Default)
                };
                right.push(
                    Action::new("definition-review", label, variant)
                        .enabled(blocked.is_none())
                        .render(false, |_, _, cx| cx.emit(DraftEvent::Review), cx),
                );
            }
        }

        let export = match &self.export {
            Export::None => None,
            Export::Writing { .. } => Some(note("definition-exporting", "Choose a folder")),
            Export::Done(text) => Some(line(
                "definition-exported",
                text.clone(),
                Tokens::foreground(),
                Role::Status,
            )),
            Export::Failed(error) => {
                Some(failure("definition-export-error", error.clone()).into_any_element())
            }
        };
        column(12.)
            .flex_none()
            .pt(px(12.))
            .border_t_1()
            .border_color(Tokens::border())
            .children(blocked.map(|reason| {
                line(
                    "definition-blocked",
                    reason,
                    Tokens::foreground(),
                    Role::Note,
                )
            }))
            .children(export)
            .child(
                row(8.)
                    .justify_between()
                    .child(row(8.).children(left))
                    .child(row(8.).justify_end().children(right)),
            )
    }
}

impl gpui_kit::Render for DraftView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        column(16.)
            .flex_auto()
            .min_h_0()
            .font_family(crate::theme::SANS)
            .text_color(Tokens::foreground())
            .track_focus(&self.focus)
            .child(self.heading(cx))
            .child(
                div()
                    .id("definition-scroll")
                    .test_support()
                    .flex()
                    .flex_col()
                    .flex_auto()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(self.body(cx).flex_none())
                    .reveal_focus_in(&self.scroll),
            )
            .child(self.footer(cx))
    }
}
