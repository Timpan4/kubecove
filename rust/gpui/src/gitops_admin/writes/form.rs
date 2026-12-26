//! The form of one change. It holds names, addresses and project settings, and the name of the
//! Secret with the credential. It never holds a credential.

use super::super::super::Inspector;
use super::super::super::controls::{Variant, button};
use super::Action;
use super::credential::{Credential, NO_CREDENTIAL};
use super::request::{self, Input as Values};
use crate::targets::TestSupportExt;
use crate::theme::Tokens;
use crate::ui;
use gpui_kit::accesskit::Toggled;
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::select::{SearchableVec, SelectEvent};
use gpui_kit::{
    AnyElement, Context, Div, Entity, FocusHandle, Role, SharedString, Subscription, Window, div,
    prelude::*, px,
};
use kubecove_lib::models::GitOpsCredentialReference;

const REPOSITORY_TYPES: [(&str, &str); 3] = [("Git", "git"), ("Helm", "helm"), ("OCI", "oci")];
/// `orphan_warnings`, by what the user chooses.
const ORPHANS: [(&str, Option<bool>); 3] = [
    ("Off", None),
    ("On", Some(false)),
    ("On with warnings", Some(true)),
];

struct Settings {
    description: Entity<InputState>,
    repositories: Entity<TextareaState>,
    destinations: Entity<TextareaState>,
    orphan_warnings: Option<bool>,
}

pub(super) struct Form {
    pub namespace: String,
    /// The section that shows the form.
    section: &'static str,
    pub action: Action,
    heading: String,
    /// What the user should know before the change.
    note: Option<String>,
    name: Option<Entity<InputState>>,
    address: Option<(&'static str, Entity<InputState>)>,
    repository_type: Option<&'static str>,
    pub credential: Option<Credential>,
    settings: Option<Settings>,
    error: Option<String>,
    /// The button that opened the form. Cancel gives it the focus back.
    opener: Option<FocusHandle>,
    _subscriptions: Vec<Subscription>,
}

impl Form {
    fn new(
        namespace: String,
        section: &'static str,
        action: Action,
        heading: String,
        note: Option<String>,
        window: &mut Window,
        cx: &mut Context<Inspector>,
    ) -> Self {
        let opener = window.focused(cx);
        let mut subscriptions = Vec::new();
        let mut input = |value: &str| {
            let value = value.to_owned();
            let input = cx.new(|cx| InputState::new(window, cx).default_value(value));
            subscriptions.push(cx.subscribe_in(
                &input,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { .. } => this.submit_admin_form(window, cx),
                    InputEvent::Change => this.clear_admin_form_error(cx),
                    _ => {}
                },
            ));
            input
        };
        let creates = matches!(
            action,
            Action::RegisterRepository | Action::RegisterDestination | Action::CreateProject
        );
        let name = creates.then(|| input(""));
        let address = match action {
            Action::RegisterRepository => Some(("URL", input(""))),
            Action::RegisterDestination => Some(("API server URL", input(""))),
            _ => None,
        };
        let project = match &action {
            Action::EditProject(project, _) => Some(Some(project.as_ref())),
            Action::CreateProject => Some(None),
            _ => None,
        };
        let description = project.map(|project| {
            let current = project.and_then(|project| project.description.as_deref());
            input(current.unwrap_or_default())
        });
        let settings = project.zip(description).map(|(project, description)| {
            let repositories = project.map_or_default(|project| project.source_repos.join("\n"));
            let destinations = project.map_or_default(|project| {
                let lines: Vec<_> = project
                    .destinations
                    .iter()
                    .map(request::destination_line)
                    .collect();
                lines.join("\n")
            });
            let mut area = |value: String| {
                let area = cx.new(|cx| TextareaState::new(window, cx).rows(3).default_value(value));
                subscriptions.push(cx.subscribe(&area, |this, _, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        this.clear_admin_form_error(cx);
                    }
                }));
                area
            };
            Settings {
                description,
                repositories: area(repositories),
                destinations: area(destinations),
                orphan_warnings: project
                    .filter(|project| project.orphans.enabled)
                    .map(|project| project.orphans.warns),
            }
        });
        let required = !matches!(action, Action::RegisterRepository);
        let credential = settings
            .is_none()
            .then(|| Credential::new(required, window, cx));
        if let Some(credential) = &credential {
            subscriptions.push(cx.subscribe(
                &credential.picker,
                |this, _, _: &SelectEvent<SearchableVec<SharedString>>, cx| {
                    this.clear_admin_form_error(cx);
                },
            ));
        }
        Self {
            repository_type: matches!(action, Action::RegisterRepository)
                .then_some(REPOSITORY_TYPES[0].1),
            namespace,
            section,
            action,
            heading,
            note,
            name,
            address,
            credential,
            settings,
            error: None,
            opener,
            _subscriptions: subscriptions,
        }
    }

    fn focus_first(&self, window: &mut Window, cx: &mut Context<Inspector>) {
        let first = self
            .name
            .as_ref()
            .or(self.settings.as_ref().map(|settings| &settings.description));
        if let Some(first) = first {
            first.update(cx, |input, cx| input.focus(window, cx));
        } else if let Some(credential) = &self.credential {
            credential
                .picker
                .update(cx, |picker, cx| picker.focus(window, cx));
        }
    }

    fn values(&self, cx: &gpui_kit::App) -> Values {
        let text = |input: &Entity<InputState>| input.read(cx).value().to_string();
        let area = |input: &Entity<TextareaState>| input.read(cx).value().to_string();
        let credential = self.credential.as_ref().and_then(|credential| {
            let chosen = credential.picker.read(cx).selected_value()?;
            let secrets = credential.secrets.data()?;
            let (name, uid) = secrets.iter().find(|(name, _)| name == chosen)?;
            Some(GitOpsCredentialReference::Secret {
                name: name.to_string(),
                uid: uid.clone(),
            })
        });
        let no_credential = self.credential.as_ref().is_some_and(|credential| {
            let chosen = credential.picker.read(cx).selected_value();
            chosen.is_some_and(|chosen| *chosen == NO_CREDENTIAL)
        });
        let settings = self.settings.as_ref();
        Values {
            name: self.name.as_ref().map(text).unwrap_or_default(),
            address: self
                .address
                .as_ref()
                .map(|(_, input)| text(input))
                .unwrap_or_default(),
            repository_type: self.repository_type.unwrap_or_default(),
            credential,
            no_credential,
            description: settings.map_or_default(|settings| text(&settings.description)),
            repositories: settings.map_or_default(|settings| area(&settings.repositories)),
            destinations: settings.map_or_default(|settings| area(&settings.destinations)),
            orphan_warnings: settings.and_then(|settings| settings.orphan_warnings),
        }
    }
}

pub(super) fn field(label: impl Into<SharedString>, control: impl IntoElement) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w(px(220.))
        .gap(px(4.))
        .child(ui::medium(ui::xs(label)))
        .child(control)
}

/// One of a few values, as a radio group.
fn choices<T: Copy + PartialEq + 'static>(
    id: &'static str,
    label: &'static str,
    options: &[(&'static str, T)],
    active: T,
    set: fn(&mut Form, T),
    cx: &mut Context<Inspector>,
) -> Div {
    let buttons: Vec<_> = options
        .iter()
        .map(|&(text, value)| {
            let on = value == active;
            let variant = if on {
                Variant::Secondary
            } else {
                Variant::Ghost
            };
            button(variant, 28., false)
                .child(text)
                .id(SharedString::from(format!("{id}:{text}")))
                .test_support()
                .role(Role::RadioButton)
                .aria_label(text)
                .aria_toggled(if on { Toggled::True } else { Toggled::False })
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(form) = &mut this.gitops_admin.writes.form {
                        set(form, value);
                        if !on {
                            form.error = None;
                        }
                        cx.notify();
                    }
                }))
        })
        .collect();
    field(
        label,
        div()
            .flex()
            .flex_wrap()
            .gap(px(4.))
            .children(buttons)
            .id(id)
            .test_support()
            .role(Role::RadioGroup)
            .aria_label(label),
    )
}

impl Inspector {
    pub(super) fn open_admin_form(
        &mut self,
        namespace: String,
        section: &'static str,
        action: Action,
        heading: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let note = match &action {
            Action::RotateRepository(target) | Action::RotateDestination(target) => {
                self.admin_owner(&namespace, target).map(|owner| {
                    format!("{owner} manages this Secret, so KubeCove does not change it here. Change its source instead.")
                })
            }
            Action::EditProject(..) => {
                Some("Roles, sync windows and signature keys stay as they are.".to_owned())
            }
            _ => None,
        };
        let form = Form::new(namespace, section, action, heading, note, window, cx);
        form.focus_first(window, cx);
        let reads = form.credential.is_some();
        self.gitops_admin.writes.form = Some(form);
        if reads {
            self.read_admin_secrets(window, cx);
        }
        cx.notify();
    }

    fn cancel_admin_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let form = self.gitops_admin.writes.form.as_mut();
        let opener = form.and_then(|form| form.opener.take());
        self.gitops_admin.close_form();
        opener
            .filter(|opener| opener.is_rendered(window))
            .unwrap_or_else(|| self.focus.clone())
            .focus(window, cx);
        cx.notify();
    }

    /// A refusal is about the input it was given for.
    fn clear_admin_form_error(&mut self, cx: &mut Context<Self>) {
        if let Some(form) = &mut self.gitops_admin.writes.form
            && form.error.take().is_some()
        {
            cx.notify();
        }
    }

    fn submit_admin_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &mut self.gitops_admin.writes.form else {
            return;
        };
        match request::change(&form.action, &form.values(cx)) {
            Ok(change) => {
                form.error = None;
                let namespace = form.namespace.clone();
                // The form stays, so a refused review can be corrected.
                self.review_admin_change(namespace, change, window, cx);
            }
            Err(error) => form.error = Some(error),
        }
        cx.notify();
    }

    /// The open form, at the top of the section it changes.
    pub(in super::super) fn admin_form(
        &self,
        namespace: &str,
        section: &str,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let form = self
            .gitops_admin
            .writes
            .form
            .as_ref()
            .filter(|form| form.namespace == namespace && form.section == section)?;
        let line = || div().flex().flex_wrap().gap(px(12.));
        let name = form.name.as_ref().map(|name| {
            field(
                "Name",
                Input::new(name).id("gitops-admin-name").aria_label("Name"),
            )
        });
        let address = form.address.as_ref().map(|(label, address)| {
            field(
                *label,
                Input::new(address)
                    .id("gitops-admin-address")
                    .aria_label(*label),
            )
        });
        let kind = form.repository_type.map(|active| {
            choices(
                "gitops-admin-type",
                "Type",
                &REPOSITORY_TYPES,
                active,
                |form, kind| form.repository_type = Some(kind),
                cx,
            )
        });
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .p(px(12.))
            .rounded(px(8.))
            .border_1()
            .border_color(Tokens::border())
            .bg(Tokens::muted().opacity(0.2))
            .child(ui::medium(ui::xs(form.heading.clone())))
            .children(
                form.note
                    .as_ref()
                    .map(|note| super::super::line("gitops-admin-form-note", note.clone())),
            );
        if name.is_some() || address.is_some() {
            body = body.child(line().children(name).children(address).children(kind));
        }
        if let Some(settings) = &form.settings {
            body = body
                .child(field(
                    "Description",
                    Input::new(&settings.description)
                        .id("gitops-admin-description")
                        .aria_label("Description"),
                ))
                .child(
                    line()
                        .child(
                            field(
                                "Source repositories",
                                div().id("gitops-admin-repositories").test_support().child(
                                    Textarea::new(&settings.repositories)
                                        .accessibility_id("gitops-admin-repositories-input")
                                        .aria_label("Source repositories"),
                                ),
                            )
                            .child(ui::muted(ui::xs(
                                "One URL or pattern per line. None allows no repository.",
                            ))),
                        )
                        .child(
                            field(
                                "Destinations",
                                div().id("gitops-admin-destinations").test_support().child(
                                    Textarea::new(&settings.destinations)
                                        .accessibility_id("gitops-admin-destinations-input")
                                        .aria_label("Destinations"),
                                ),
                            )
                            .child(ui::muted(ui::xs(
                                "One per line: cluster URL or name, a space, then the namespace.",
                            ))),
                        ),
                )
                .child(choices(
                    "gitops-admin-orphans",
                    "Orphan monitoring",
                    &ORPHANS,
                    settings.orphan_warnings,
                    |form, value| {
                        if let Some(settings) = &mut form.settings {
                            settings.orphan_warnings = value;
                        }
                    },
                    cx,
                ));
        }
        if let Some(credential) = &form.credential {
            body = body.child(self.credential_field(namespace, section, credential, cx));
        }
        let error = form.error.as_ref().map(|error| {
            ui::xs(error.clone())
                .text_color(Tokens::destructive())
                .id("gitops-admin-form-error")
                .test_support()
                .role(Role::Alert)
                .aria_label(error.clone())
        });
        let actions = div()
            .flex()
            .gap(px(8.))
            .child(
                button(Variant::Default, 28., false)
                    .child("Review change")
                    .id("gitops-admin-form-review")
                    .test_support()
                    .role(Role::Button)
                    .aria_label("Review change")
                    .on_click(
                        cx.listener(|this, _, window, cx| this.submit_admin_form(window, cx)),
                    ),
            )
            .child(
                button(Variant::Outline, 28., false)
                    .child("Cancel")
                    .id("gitops-admin-form-cancel")
                    .test_support()
                    .role(Role::Button)
                    .aria_label("Cancel")
                    .on_click(
                        cx.listener(|this, _, window, cx| this.cancel_admin_form(window, cx)),
                    ),
            );
        Some(
            body.children(error)
                .child(actions)
                .id("gitops-admin-form")
                .test_support()
                .role(Role::Form)
                .aria_label(form.heading.clone())
                .into_any_element(),
        )
    }
}
