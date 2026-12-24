//! The actions Argo CD reports for the selected managed resource. The server decides which exist,
//! which can run now and which parameters they take.
use super::super::controls::{self, Variant};
use super::super::request::Fetch;
use super::super::{Inspector, detail::Detail};
use super::panels::{caps, panel as card};
use super::review_panel::{Facts, object_label};
use super::tab::ArgoTab;
use crate::argo_app::Change;
use crate::targets::TestSupportExt;
use crate::theme::Tokens;
use crate::ui;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::{Context, Div, Entity, SharedString, Window, div, prelude::*, px};
use kubecove_lib::models::{ArgoManagedResource, ArgoOperationRequest};
use serde_json::Value;

/// One reported action with an input for each parameter.
pub(super) struct ResourceAction {
    name: String,
    label: String,
    disabled: bool,
    parameters: Vec<Parameter>,
}

struct Parameter {
    name: String,
    input: Entity<InputState>,
}

/// Resource actions of the focused change. A new focus replaces them.
pub(super) type Actions = Fetch<Vec<ResourceAction>>;

pub(super) fn reported(
    actions: &[Value],
    window: &mut Window,
    cx: &mut Context<Inspector>,
) -> Vec<ResourceAction> {
    let mut reported = Vec::with_capacity(actions.len());
    for action in actions {
        let text = |field: &str| action.get(field).and_then(Value::as_str);
        // Older servers report plain names.
        let Some(name) = action.as_str().or_else(|| text("name")) else {
            continue;
        };
        let label = text("displayName").filter(|label| !label.is_empty());
        let mut parameters = Vec::new();
        for parameter in action
            .get("params")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let text = |field: &str| parameter.get(field).and_then(Value::as_str);
            let Some(name) = text("name") else {
                continue;
            };
            let default = text("default").unwrap_or_default().to_owned();
            parameters.push(Parameter {
                name: name.to_owned(),
                input: cx.new(|cx| InputState::new(window, cx).default_value(default)),
            });
        }
        reported.push(ResourceAction {
            name: name.to_owned(),
            label: label.unwrap_or(name).to_owned(),
            disabled: action.get("disabled").and_then(Value::as_bool) == Some(true),
            parameters,
        });
    }
    reported
}

/// The identity Argo CD finds the resource by, without its manifests or status.
fn identity(resource: &ArgoManagedResource) -> ArgoManagedResource {
    ArgoManagedResource {
        group: resource.group.clone(),
        version: resource.version.clone(),
        kind: resource.kind.clone(),
        namespace: resource.namespace.clone(),
        name: resource.name.clone(),
        ..Default::default()
    }
}

impl Inspector {
    fn review_argo_resource_action(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(mut request) = self.argo_request("resourceAction") else {
            return;
        };
        if self.argo_operation_busy(&request.application) {
            return;
        }
        let Detail::Ready(detail) = &self.detail else {
            return;
        };
        let Some(state) = detail.argo.as_ref() else {
            return;
        };
        if state.operation.in_flight().is_some() {
            return;
        }
        let Some(action) = state.actions.ready().and_then(|actions| actions.get(index)) else {
            return;
        };
        let Some(resource) = state.focused_resource() else {
            return;
        };
        // An empty value falls back to the reported default in Rust, which also checks its type.
        let parameters: serde_json::Map<String, Value> = action
            .parameters
            .iter()
            .filter_map(|parameter| {
                let value = parameter.input.read(cx).value().trim().to_owned();
                (!value.is_empty()).then(|| (parameter.name.clone(), Value::String(value)))
            })
            .collect();
        request.resources = vec![identity(resource)];
        request.resource_action = Some(action.name.clone());
        request.resource_action_parameters =
            (!parameters.is_empty()).then_some(Value::Object(parameters));
        self.start_argo_review(request, window, cx);
    }
}

pub(super) fn facts(request: &ArgoOperationRequest) -> Facts {
    let mut rows = vec![(
        "Action".into(),
        request.resource_action.clone().unwrap_or_default(),
    )];
    if let Some(resource) = request.resources.first() {
        rows.push((
            "Resource".into(),
            object_label(
                resource.kind.as_deref(),
                resource.namespace.as_deref(),
                resource.name.as_deref(),
            ),
        ));
    }
    rows.extend(
        request
            .resource_action_parameters
            .as_ref()
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
            .map(|(name, value)| (name.clone(), super::raw(value))),
    );
    Facts {
        section: "Resource action",
        rows,
        note: "Argo CD changes the live resource directly. A later sync can overwrite it, so change the Application's source to keep it.",
    }
}

fn message(text: impl Into<SharedString>) -> impl IntoElement {
    let text = text.into();
    ui::muted(ui::xs(text.clone()))
        .id("argo-resource-actions-text")
        .test_support()
        .aria_label(text)
}

/// The actions of the focused change, or why there are none.
pub(super) fn panel(
    state: &ArgoTab,
    change: &Change,
    connected: bool,
    busy: bool,
    cx: &mut Context<Inspector>,
) -> Div {
    let body = card()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(caps("Resource actions"))
        .child(ui::xs(change.label.clone()));
    if !connected {
        return body.child(message(
            "Resource actions need a connected Argo CD profile. The Kubernetes API does not report them.",
        ));
    }
    let busy = busy || state.operation.in_flight().is_some();
    match &state.actions {
        // Idle lasts while the comparison that also brings the actions is read.
        Fetch::Idle | Fetch::Loading { .. } => body.child(message("Loading resource actions…")),
        Fetch::Failed(error) => body
            .child(message(format!("Resource actions unavailable. {error}")))
            .child(
                div().flex().child(
                    controls::button(Variant::Outline, 24., false)
                        .id("argo-resource-actions-retry")
                        .test_support()
                        .child("Retry resource actions")
                        .on_click(cx.listener(|this, _, window, cx| {
                            let index = this.argo_tab_state().and_then(|state| state.focus);
                            this.focus_argo_resource(index, window, cx);
                        })),
                ),
            ),
        Fetch::Ready(actions) if actions.is_empty() => {
            body.child(message("Argo CD reports no actions for this resource."))
        }
        Fetch::Ready(actions) => body.children(
            actions
                .iter()
                .enumerate()
                .map(|(index, action)| row(index, action, busy, cx))
                .collect::<Vec<_>>(),
        ),
    }
}

fn row(index: usize, action: &ResourceAction, busy: bool, cx: &mut Context<Inspector>) -> Div {
    const DISABLED: &str =
        "Argo CD reports this action as disabled for the resource's current state.";
    let disabled = action.disabled || busy;
    let label = format!("Review {}", action.label);
    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .pt(px(8.))
        .border_t_1()
        .border_color(Tokens::border())
        .child(ui::medium(ui::xs(action.label.clone())))
        .children(action.parameters.iter().map(|parameter| {
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(ui::xs(parameter.name.clone()))
                .child(
                    Input::new(&parameter.input)
                        .id(SharedString::from(format!(
                            "argo-resource-parameter:{}:{}",
                            action.label, parameter.name
                        )))
                        .aria_label(parameter.name.clone())
                        .disabled(action.disabled),
                )
        }))
        .when(action.disabled, |row| {
            row.child(
                ui::muted(ui::xs(DISABLED))
                    .id(SharedString::from(format!(
                        "argo-resource-action-reason:{}",
                        action.label
                    )))
                    .test_support()
                    .aria_label(DISABLED),
            )
        })
        .child(
            div().flex().child(
                controls::button(Variant::Outline, 24., disabled)
                    .id(SharedString::from(format!(
                        "argo-resource-action:{}",
                        action.label
                    )))
                    .test_support()
                    .aria_label(label.clone())
                    .aria_description(if disabled { "disabled" } else { "enabled" })
                    .child(label)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if !disabled {
                            this.review_argo_resource_action(index, window, cx);
                        }
                    })),
            ),
        )
}
