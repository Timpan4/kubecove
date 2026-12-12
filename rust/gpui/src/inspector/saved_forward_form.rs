//! `SavedPortForwardForm.svelte`: explicit Service scope and ports, never a Pod preset.
use super::{
    Inspector,
    controls::{Variant, button, metadata},
};
use crate::targets::TestSupportExt;
use crate::{theme::Tokens, ui};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, SharedString, Subscription, Window, div,
    prelude::*, px,
};
use kubecove_lib::models::PortForwardRequest;

pub(super) struct PresetForm {
    /// The preset list the form saves into, fixed when the form opens.
    key: String,
    /// The edited entry's index in that list, kept in step by `preset_removed`.
    editing: Option<usize>,
    label: Entity<InputState>,
    context: Entity<InputState>,
    namespace: Entity<InputState>,
    service: Entity<InputState>,
    /// `InputEvent::Change` omits the old value. Keep the last target in dependency order.
    previous: [SharedString; 3],
    remote: Entity<InputState>,
    local: Entity<InputState>,
    error: Option<(Field, String)>,
    subscriptions: Vec<Subscription>,
}

#[derive(Clone, Copy, PartialEq)]
enum Field {
    Context,
    Namespace,
    Service,
    Remote,
    Local,
    Form,
}

impl PresetForm {
    fn error_for(&self, field: Field) -> Option<AnyElement> {
        let (_, message) = self.error.as_ref().filter(|(key, _)| *key == field)?;
        Some(
            ui::xs(message.clone())
                .id("preset-error")
                .test_support()
                .role(gpui_kit::Role::Alert)
                .aria_label(message.clone())
                .text_color(Tokens::destructive())
                .into_any_element(),
        )
    }

    fn ports(&self, cx: &App) -> Result<(u16, Option<u16>), (Field, String)> {
        let parse = |value: &str, field, label: &str, minimum| {
            let value = value.trim();
            if value.is_empty() {
                return Err((field, format!("{label} is required")));
            }
            if !value.bytes().all(|b| b.is_ascii_digit()) {
                return Err((field, format!("{label} must be a number")));
            }
            value
                .parse::<u16>()
                .ok()
                .filter(|p| *p >= minimum)
                .ok_or_else(|| {
                    (
                        field,
                        format!("{label} must be between {minimum} and 65535"),
                    )
                })
        };
        let remote = parse(
            &self.remote.read(cx).value(),
            Field::Remote,
            "Service port",
            1,
        )?;
        let local = self.local.read(cx).value();
        let local = (!local.trim().is_empty())
            .then(|| parse(&local, Field::Local, "Local port", 1024))
            .transpose()?;
        Ok((remote, local))
    }
}

fn labeled(label: &'static str, input: impl IntoElement) -> gpui_kit::Div {
    div()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(ui::medium(ui::xs(label)))
        .child(input)
}

#[derive(Clone, Copy)]
enum Target {
    Context,
    Namespace,
    Service,
}

impl Target {
    const ALL: [Self; 3] = [Self::Context, Self::Namespace, Self::Service];

    fn input(self, form: &PresetForm) -> &Entity<InputState> {
        match self {
            Self::Context => &form.context,
            Self::Namespace => &form.namespace,
            Self::Service => &form.service,
        }
    }

    fn options(self, view: &Inspector, cx: &App) -> Vec<String> {
        let Some(form) = &view.sessions.form else {
            return vec![];
        };
        let context = form.context.read(cx).value();
        let context = context.trim();
        match self {
            Self::Context => view.workspace_contexts(),
            Self::Namespace => view.target_namespaces(context).into_iter().collect(),
            Self::Service => {
                let namespace = form.namespace.read(cx).value();
                let mut names: Vec<_> = view
                    .target_rows(context)
                    .filter(|row| {
                        row.kind == "Service"
                            && metadata::group(row).is_empty()
                            && row.namespace.as_deref() == Some(namespace.trim())
                    })
                    .map(|row| row.name.clone())
                    .collect();
                names.sort_unstable();
                names.dedup();
                names
            }
        }
    }

    fn changed(self, form: &mut PresetForm, window: &mut Window, cx: &mut Context<Inspector>) {
        let owner = match self {
            Self::Context => Field::Context,
            Self::Namespace => Field::Namespace,
            Self::Service => Field::Service,
        };
        if form
            .error
            .as_ref()
            .is_some_and(|(field, _)| *field == owner)
        {
            form.error = None;
        }
        let value = self.input(form).read(cx).value();
        let previous = &mut form.previous[self as usize];
        if previous.trim() == value.trim() {
            return;
        }
        *previous = value;
        // set_value does not emit Change, so clear the dependent snapshots here too.
        for &field in &Self::ALL[self as usize + 1..] {
            form.previous[field as usize] = SharedString::default();
            field
                .input(form)
                .update(cx, |input, cx| input.set_value("", window, cx));
        }
        form.remote
            .update(cx, |input, cx| input.set_value("", window, cx));
    }

    fn field(self, form: &PresetForm, cx: &mut Context<Inspector>) -> gpui_kit::Div {
        let (id, label, title, field) = match self {
            Self::Context => (
                "preset-context",
                "Saved forward cluster context",
                "Cluster context",
                Field::Context,
            ),
            Self::Namespace => (
                "preset-namespace",
                "Saved forward namespace",
                "Namespace",
                Field::Namespace,
            ),
            Self::Service => (
                "preset-service",
                "Saved forward Service name",
                "Service name",
                Field::Service,
            ),
        };
        let input = metadata::field(
            self.input(form),
            id,
            label,
            move |view, cx| self.options(view, cx),
            move |view, value, window, cx| {
                let Some(form) = &mut view.sessions.form else {
                    return;
                };
                let input = self.input(form);
                if input.read(cx).value().as_str() != value {
                    input.update(cx, |input, cx| {
                        input.set_value(value.to_owned(), window, cx)
                    });
                    self.changed(form, window, cx);
                }
            },
            cx,
        );
        labeled(title, input).children(form.error_for(field))
    }
}
impl Inspector {
    pub(super) fn reset_preset_scope(&mut self) {
        if self
            .sessions
            .form
            .as_ref()
            .is_some_and(|form| form.key != self.preset_key())
        {
            self.sessions.form = None;
        }
    }

    pub(super) fn open_preset_form(
        &mut self,
        editing: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = self.preset_key();
        let saved = editing.and_then(|i| {
            self.persisted
                .saved_forward_presets
                .get(&key)
                .and_then(|p| p.get(i))
        });
        let editing = editing.filter(|_| saved.is_some());
        let label = saved.map_or_default(|p| p.label.clone());
        let request = saved.map(|p| &p.request);
        let context = request
            .map(|p| p.cluster_context.clone())
            .unwrap_or_else(|| self.scope.context.clone());
        let namespace = request.map(|p| p.namespace.clone()).unwrap_or_default();
        let service = request
            .and_then(|p| p.target_name.clone())
            .unwrap_or_default();
        let remote = request.map_or_default(|p| p.remote_port.to_string());
        let local = request
            .and_then(|p| p.local_port)
            .map_or_default(|p| p.to_string());
        let mut form = PresetForm {
            key,
            editing,
            previous: [
                context.clone().into(),
                namespace.clone().into(),
                service.clone().into(),
            ],
            label: cx.new(|cx| {
                InputState::new(window, cx)
                    .default_value(label)
                    .placeholder("Label")
            }),
            context: cx.new(|cx| {
                InputState::new(window, cx)
                    .default_value(context)
                    .placeholder("Cluster context")
            }),
            namespace: cx.new(|cx| {
                InputState::new(window, cx)
                    .default_value(namespace)
                    .placeholder("Namespace")
            }),
            service: cx.new(|cx| {
                InputState::new(window, cx)
                    .default_value(service)
                    .placeholder("Service name")
            }),
            remote: cx.new(|cx| {
                InputState::new(window, cx)
                    .default_value(remote)
                    .placeholder("Service port")
            }),
            local: cx.new(|cx| {
                InputState::new(window, cx)
                    .default_value(local)
                    .placeholder("Local port (auto)")
            }),
            error: None,
            subscriptions: Vec::new(),
        };
        for field in Target::ALL {
            let subscription = cx.subscribe_in(
                field.input(&form),
                window,
                move |view, _, event, window, cx| {
                    if matches!(event, InputEvent::Change)
                        && let Some(form) = &mut view.sessions.form
                    {
                        field.changed(form, window, cx);
                        cx.notify();
                    }
                },
            );
            form.subscriptions.push(subscription);
        }
        for (input, owner) in [(&form.remote, Field::Remote), (&form.local, Field::Local)] {
            form.subscriptions
                .push(cx.subscribe(input, move |view, _, event, cx| {
                    if matches!(event, InputEvent::Change)
                        && let Some(form) = &mut view.sessions.form
                        && form
                            .error
                            .as_ref()
                            .is_some_and(|(field, _)| *field == owner)
                    {
                        form.error = None;
                        cx.notify();
                    }
                }));
        }
        self.sessions.form = Some(form);
        cx.notify();
    }
    /// `SavedPortForwardForm.svelte`: rounded-md border bg-muted/20 p-3, grid gap-3 md:grid-cols-3.
    pub(super) fn preset_form(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let form = self.sessions.form.as_ref()?;
        Some(
            div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .p(px(12.))
                .mx(px(12.))
                .rounded(px(6.))
                .border_1()
                .border_color(Tokens::border())
                .bg(Tokens::muted().opacity(0.2))
                .child(
                    div()
                        .grid()
                        .grid_cols(3)
                        .gap(px(12.))
                        .child(labeled(
                            "Label (optional)",
                            Input::new(&form.label)
                                .id("preset-label")
                                .aria_label("Saved forward label"),
                        ))
                        .child(Target::Context.field(form, cx))
                        .child(Target::Namespace.field(form, cx))
                        .child(Target::Service.field(form, cx))
                        .child(
                            labeled(
                                "Service port (1–65535)",
                                Input::new(&form.remote)
                                    .id("preset-remote")
                                    .aria_label("Saved forward Service port"),
                            )
                            .children(form.error_for(Field::Remote)),
                        )
                        .child(
                            labeled(
                                "Local port (1024–65535 or blank)",
                                Input::new(&form.local)
                                    .id("preset-local")
                                    .aria_label("Saved forward local port"),
                            )
                            .children(form.error_for(Field::Local)),
                        ),
                )
                .children(form.error_for(Field::Form))
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap(px(8.))
                        .child(
                            button(Variant::Outline, 28., false)
                                .id("preset-cancel")
                                .test_support()
                                .child(ui::xs("Cancel"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.sessions.form = None;
                                    cx.notify();
                                })),
                        )
                        .child(
                            button(Variant::Default, 28., false)
                                .id("preset-save")
                                .test_support()
                                .child(ui::xs(if form.editing.is_some() {
                                    "Save changes"
                                } else {
                                    "Save forward"
                                }))
                                .on_click(cx.listener(|this, _, _, cx| this.submit_preset(cx))),
                        ),
                )
                .into_any_element(),
        )
    }
    /// `LiveSessionsSurface.svelte` `deleteSavedPortForward`: deleting the
    /// edited preset closes the form; deleting an earlier one keeps the form
    /// on the same preset.
    pub(super) fn preset_removed(&mut self, key: &str, removed: usize) {
        let Some(form) = self.sessions.form.as_mut().filter(|f| f.key == key) else {
            return;
        };
        let editing = form.editing;
        match editing {
            Some(i) if i == removed => self.sessions.form = None,
            Some(i) if i > removed => form.editing = Some(i - 1),
            _ => {}
        }
    }
    fn submit_preset(&mut self, cx: &mut Context<Self>) {
        let env = self.session_env_var();
        let contexts = self.workspace_contexts();
        let Some(form) = &mut self.sessions.form else {
            return;
        };
        let context = form.context.read(cx).value().trim().to_owned();
        let namespace = form.namespace.read(cx).value().trim().to_owned();
        let service = form.service.read(cx).value().trim().to_owned();
        let validation = if context.is_empty() {
            Err((Field::Context, "Cluster context is required".into()))
        } else if namespace.is_empty() {
            Err((Field::Namespace, "Namespace is required".into()))
        } else if service.is_empty() {
            Err((Field::Service, "Service name is required".into()))
        } else {
            form.ports(cx)
        };
        let (remote, port) = match validation {
            Ok(ports) if contexts.contains(&context) => ports,
            Ok(_) => {
                form.error = Some((
                    Field::Context,
                    "Cluster context must be in the current workspace scope.".into(),
                ));
                cx.notify();
                return;
            }
            Err(error) => {
                form.error = Some(error);
                cx.notify();
                return;
            }
        };
        let request = PortForwardRequest {
            cluster_context: context,
            kubeconfig_env_var: env,
            namespace,
            target_kind: Some("Service".into()),
            browser_scheme: None,
            target_name: Some(service),
            pod_name: None,
            remote_port: remote.into(),
            local_port: port.map(i64::from),
        };
        let presets = self
            .persisted
            .saved_forward_presets
            .entry(form.key.clone())
            .or_default();
        let saved = crate::preferences::SavedForward {
            request,
            label: form.label.read(cx).value().trim().to_owned(),
        };
        match form.editing {
            Some(i) => {
                let Some(entry) = presets.get_mut(i) else {
                    form.error = Some((Field::Form, "This saved forward no longer exists.".into()));
                    cx.notify();
                    return;
                };
                *entry = saved;
            }
            None => presets.push(saved),
        }
        self.sessions.form = None;
        self.save_preferences(cx);
        cx.notify();
    }
}
