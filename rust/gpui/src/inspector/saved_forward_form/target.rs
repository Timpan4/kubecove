//! Target fields and the dependent values cleared by their edits.
use super::{Field, Inspector, PresetForm, labeled};
use crate::inspector::controls::metadata;
use gpui_kit::component::input::InputState;
use gpui_kit::{App, Context, Entity, SharedString, Window, prelude::*};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Target {
    Context,
    Namespace,
    Service,
}

impl Target {
    pub(super) const ALL: [Self; 3] = [Self::Context, Self::Namespace, Self::Service];

    pub(super) fn input(self, form: &PresetForm) -> &Entity<InputState> {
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

    fn owner(self) -> Field {
        match self {
            Self::Context => Field::Context,
            Self::Namespace => Field::Namespace,
            Self::Service => Field::Service,
        }
    }

    /// The explanation shown when this target change clears the Service port.
    /// Same strings as `resetMessages` in `savedPortForwardReset.ts`.
    pub(super) fn reset_message(self) -> &'static str {
        match self {
            Self::Context => {
                "Service port cleared because the cluster context changed. Enter it again for the Service you choose."
            }
            Self::Namespace => {
                "Service port cleared because the namespace changed. Enter it again for the Service you choose."
            }
            Self::Service => {
                "Service port cleared because the Service changed. Enter it again for the Service you choose."
            }
        }
    }

    pub(super) fn changed(
        self,
        form: &mut PresetForm,
        window: &mut Window,
        cx: &mut Context<Inspector>,
    ) {
        let value = self.input(form).read(cx).value();
        let previous = &mut form.previous[self as usize];
        if previous.trim() == value.trim() {
            return;
        }
        *previous = value;
        form.clear_error(self.owner());
        // The explanation names only a port that was set, so read it before the clear below.
        let port_was_set = !form.remote.read(cx).value().trim().is_empty();
        // set_value does not emit Change, so clear the dependent snapshots here too.
        for &field in &Self::ALL[self as usize + 1..] {
            form.clear_error(field.owner());
            form.previous[field as usize] = SharedString::default();
            field
                .input(form)
                .update(cx, |input, cx| input.set_value("", window, cx));
        }
        form.clear_error(Field::Remote);
        form.remote
            .update(cx, |input, cx| input.set_value("", window, cx));
        // Further keystrokes in this same field still explain the original reset.
        if form.port_reset != Some(self) {
            form.port_reset = port_was_set.then_some(self);
        }
    }

    pub(super) fn field(self, form: &PresetForm, cx: &mut Context<Inspector>) -> gpui_kit::Div {
        let (id, label, title) = match self {
            Self::Context => (
                "preset-context",
                "Saved forward cluster context",
                "Cluster context",
            ),
            Self::Namespace => ("preset-namespace", "Saved forward namespace", "Namespace"),
            Self::Service => (
                "preset-service",
                "Saved forward Service name",
                "Service name",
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
        labeled(title, input).children(form.error_for(self.owner()))
    }
}
