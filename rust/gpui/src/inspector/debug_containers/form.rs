//! The setup form: image, target container, shell and security profile.

use super::super::Inspector;
use super::super::controls::{Variant, button};
use super::model;
use super::state::DebugContainers;
use super::view::note;
use crate::targets::TestSupportExt;
use crate::ui;
use gpui_kit::accesskit::Toggled;
use gpui_kit::base::A11yDisabledExt;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::{
    AnyElement, App, AppContext, Context, Div, Entity, SharedString, Subscription, Window, div,
    prelude::*, px,
};
use kubecove_lib::models::{DebugContainerState, DebugProfile, DebugShell};

#[derive(Clone, Copy, PartialEq, Eq)]
enum ImageChoice {
    /// An index into `DebugContainerState::images`.
    Vetted(usize),
    Other,
}

pub(super) struct Form {
    /// The defaults came from a read, so a later one keeps the user's choices.
    filled: bool,
    image: ImageChoice,
    reference: Entity<InputState>,
    pub(super) target: Option<String>,
    pub(super) shell: DebugShell,
    pub(super) profile: DebugProfile,
    _changed: Subscription,
}

impl Form {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Inspector>) -> Self {
        let reference = cx.new(|cx| {
            InputState::new(window, cx).placeholder("registry.example.com/tools/debug:1.0")
        });
        let changed = cx.subscribe(&reference, |_, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        Self {
            filled: false,
            image: ImageChoice::Vetted(0),
            reference,
            target: None,
            shell: DebugShell::Sh,
            profile: DebugProfile::General,
            _changed: changed,
        }
    }

    pub(super) fn fill(&mut self, state: &DebugContainerState) {
        if !self.filled {
            self.filled = true;
            self.target.clone_from(&state.default_target_container);
            if state.images.is_empty() {
                self.image = ImageChoice::Other;
            }
        }
        self.fit_shell(state);
    }

    /// A vetted image starts only the shells it has.
    fn fit_shell(&mut self, state: &DebugContainerState) {
        let shells = self.shells(state);
        if !shells.contains(&self.shell)
            && let Some(first) = shells.first()
        {
            self.shell = *first;
        }
    }

    fn choose_image(&mut self, image: ImageChoice, state: &DebugContainerState) {
        self.image = image;
        if let ImageChoice::Vetted(index) = image
            && let Some(first) = state
                .images
                .get(index)
                .and_then(|image| image.shells.first())
        {
            self.shell = *first;
        }
    }

    fn shells<'a>(&self, state: &'a DebugContainerState) -> &'a [DebugShell] {
        match self.image {
            ImageChoice::Vetted(index) => state
                .images
                .get(index)
                .map_or(model::SHELLS, |image| image.shells.as_slice()),
            ImageChoice::Other => model::SHELLS,
        }
    }

    /// The chosen reference, or `None` while the typed one is empty.
    pub(super) fn image(&self, state: &DebugContainerState, cx: &App) -> Option<String> {
        match self.image {
            ImageChoice::Vetted(index) => {
                state.images.get(index).map(|image| image.reference.clone())
            }
            ImageChoice::Other => {
                let typed = self.reference.read(cx).value();
                let typed = typed.trim();
                (!typed.is_empty()).then(|| typed.to_owned())
            }
        }
    }
}

/// Applies a click to the open form with the choices it was drawn from.
fn change<F: Fn(&mut Form, &DebugContainerState) + 'static>(
    cx: &Context<Inspector>,
    apply: F,
) -> impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static + use<F> {
    let inspector = cx.weak_entity();
    move |_, _, cx| {
        let _ = inspector.update(cx, |this, cx| {
            this.change_debug_form(|form, state| apply(form, state), cx);
        });
    }
}

fn field(label: &'static str, control: impl IntoElement) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(ui::medium(ui::xs(label)))
        .child(control)
}

fn group(id: &'static str, label: &'static str, options: Vec<AnyElement>) -> AnyElement {
    div()
        .flex()
        .flex_wrap()
        .gap(px(4.))
        .children(options)
        .id(id)
        .test_support()
        .role(gpui_kit::Role::RadioGroup)
        .aria_label(label)
        .into_any_element()
}

fn option(
    id: String,
    label: String,
    help: Option<String>,
    selected: bool,
    on_click: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let variant = if selected {
        Variant::Default
    } else {
        Variant::Outline
    };
    // An image reference can be longer than the pane, so an option grows instead of clipping it.
    button(variant, 24., false)
        .h_auto()
        .min_h(px(24.))
        .max_w_full()
        .flex_shrink_1()
        .whitespace_normal()
        .id(SharedString::from(id))
        .test_support()
        .role(gpui_kit::Role::RadioButton)
        .aria_label(label.clone())
        .when_some(help, |option, help| option.aria_description(help))
        .aria_selected(selected)
        .aria_toggled(if selected {
            Toggled::True
        } else {
            Toggled::False
        })
        .child(div().min_w_0().child(label))
        .on_click(on_click)
        .into_any_element()
}

/// The form, or `None` until the Pod was read.
pub(super) fn view(
    debug: &DebugContainers,
    locked: bool,
    cx: &mut Context<Inspector>,
) -> Option<AnyElement> {
    let (form, state) = (debug.form.as_ref()?, debug.state.data()?);
    let reason = model::blocked(state);
    let disabled = locked || reason.is_some() || form.image(state, cx).is_none();
    let review = button(Variant::Default, 28., disabled)
        .id("debug-review-start")
        .test_support()
        .role(gpui_kit::Role::Button)
        .aria_label("Review")
        .child("Review")
        .when(!disabled, |button| {
            button.on_click(
                cx.listener(|this, _, window, cx| this.review_debug_container(window, cx)),
            )
        })
        .a11y_disabled(disabled);
    let cancel = button(Variant::Outline, 28., false)
        .id("debug-form-cancel")
        .test_support()
        .role(gpui_kit::Role::Button)
        .aria_label("Cancel")
        .child("Cancel")
        .on_click(cx.listener(|this, _, _, cx| this.close_debug_form(cx)));
    Some(
        div()
            .id("debug-form")
            .test_support()
            .role(gpui_kit::Role::Group)
            .aria_label("Debug container")
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(image_field(form, state, cx))
            .child(target_field(form, state, cx))
            .child(shell_field(form, state, cx))
            .child(profile_field(form, cx))
            .children(reason.map(|reason| note("debug-blocked", reason.to_owned())))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_end()
                    .gap(px(8.))
                    .child(cancel)
                    .child(review),
            )
            .into_any_element(),
    )
}

fn image_field(form: &Form, state: &DebugContainerState, cx: &mut Context<Inspector>) -> Div {
    let mut options: Vec<_> = state
        .images
        .iter()
        .enumerate()
        .map(|(index, image)| {
            let choice = ImageChoice::Vetted(index);
            option(
                format!("debug-image:{index}"),
                image.reference.clone(),
                Some(image.purpose.clone()),
                form.image == choice,
                change(cx, move |form, state| form.choose_image(choice, state)),
            )
        })
        .collect();
    let other = form.image == ImageChoice::Other;
    options.push(option(
        "debug-image:other".to_owned(),
        "Other image…".to_owned(),
        None,
        other,
        change(cx, |form, state| {
            form.choose_image(ImageChoice::Other, state)
        }),
    ));
    let purpose = match form.image {
        ImageChoice::Vetted(index) => state.images.get(index).map(|image| image.purpose.clone()),
        ImageChoice::Other => None,
    };
    field("Image", group("debug-images", "Image", options))
        .children(purpose.map(|purpose| ui::muted(ui::xs(purpose))))
        .when(other, |column| {
            column.child(field(
                "Image reference",
                Input::new(&form.reference)
                    .id("debug-image-reference")
                    .aria_label("Image reference")
                    .text_xs()
                    .h(px(28.))
                    .w_full(),
            ))
        })
}

fn target_field(form: &Form, state: &DebugContainerState, cx: &mut Context<Inspector>) -> Div {
    let mut options = vec![option(
        "debug-target-none".to_owned(),
        "None".to_owned(),
        None,
        form.target.is_none(),
        change(cx, |form, _| form.target = None),
    )];
    options.extend(state.target_containers.iter().map(|container| {
        let name = container.name.clone();
        option(
            format!("debug-target:{name}"),
            name.clone(),
            (!container.running).then(|| "Not running".to_owned()),
            form.target.as_ref() == Some(&name),
            change(cx, move |form, _| form.target = Some(name.clone())),
        )
    }));
    let stopped = state
        .target_containers
        .iter()
        .any(|container| form.target.as_ref() == Some(&container.name) && !container.running);
    let help = if state.host_processes {
        "This Pod uses the processes of its Node, so the shell sees every process on the Node."
    } else if state.shares_process_namespace {
        "The containers of this Pod already share their processes."
    } else if form.target.is_none() {
        "The shell sees only its own processes."
    } else if stopped {
        "This container does not run now, so the debug container may not start."
    } else {
        "The shell sees the processes of this container."
    };
    field(
        "Target container",
        group("debug-targets", "Target container", options),
    )
    .child(note("debug-processes-hint", help.into()))
}

fn shell_field(form: &Form, state: &DebugContainerState, cx: &mut Context<Inspector>) -> Div {
    let options = form
        .shells(state)
        .iter()
        .map(|shell| {
            let shell = *shell;
            let path = model::shell_path(shell);
            option(
                format!("debug-shell:{path}"),
                path.to_owned(),
                None,
                form.shell == shell,
                change(cx, move |form, _| form.shell = shell),
            )
        })
        .collect();
    field("Shell", group("debug-shells", "Shell", options))
}

fn profile_field(form: &Form, cx: &mut Context<Inspector>) -> Div {
    let options = model::PROFILES
        .map(|profile| {
            let label = model::profile_label(profile);
            option(
                format!("debug-profile:{label}"),
                label.to_owned(),
                Some(model::profile_help(profile).to_owned()),
                form.profile == profile,
                change(cx, move |form, _| form.profile = profile),
            )
        })
        .into();
    field(
        "Security profile",
        group("debug-profiles", "Security profile", options),
    )
    .child(ui::muted(ui::xs(model::profile_help(form.profile))))
}
