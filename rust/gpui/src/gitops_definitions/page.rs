//! What the Inspector shows of definitions: the page with the templates and the open drafts, the
//! dialog around a draft, and the buttons that open it. `DefinitionsPage.svelte`.

use super::parts::{column, failure, group, item, note, reading, row};
use super::{Open, model};
use crate::gitops_surface::Focus;
use crate::inspector::area;
use crate::inspector::controls::{Variant, button};
use crate::inspector::delivery_trace::live_uid;
use crate::inspector::detail::ResourceDetail;
use crate::inspector::{Inspector, keyboard_focus};
use crate::targets::{ObservedElement, TestSupportExt};
use crate::theme::Tokens;
use crate::ui;
use gpui_kit::base::{A11yDisabledExt, FocusTrapElement};
use gpui_kit::{
    AnyElement, ClickEvent, Context, Div, Focusable, KeyDownEvent, MouseButton, Role, SharedString,
    Stateful, Window, div, prelude::*, px, relative,
};
use kubecove_lib::models::{DeliveryProvider, PlanObjectRef, PlanSelectedObject};

fn action(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    variant: Variant,
) -> ObservedElement<Stateful<Div>> {
    button(variant, 28., false)
        .id(id.into())
        .test_support()
        .role(Role::Button)
        .aria_label(label.into())
}

/// The object that "Edit definition" opens. `None` for another kind, before the UID was read, and
/// when another object has this name now.
fn target(detail: &ResourceDetail) -> Option<PlanSelectedObject> {
    let summary = &detail.data.summary;
    let api_version = summary.api_version.clone()?;
    if !model::is_definition(&api_version, &summary.kind) || summary.namespace.is_none() {
        return None;
    }
    let live = live_uid(detail);
    let uid = detail.listed_uid.clone().or_else(|| live.clone())?;
    if live.is_some_and(|live| live != uid) {
        return None;
    }
    Some(PlanSelectedObject {
        object: PlanObjectRef {
            api_version,
            kind: summary.kind.clone(),
            namespace: summary.namespace.clone(),
            name: summary.name.clone(),
        },
        uid,
    })
}

/// "Edit definition" in the details of an Argo CD or Flux object.
pub(in crate::inspector) fn edit_button(
    detail: &ResourceDetail,
    cx: &mut Context<Inspector>,
) -> Option<AnyElement> {
    let target = target(detail)?;
    let context = detail.data.summary.cluster.clone();
    let edit = action("edit-definition", "Edit definition", Variant::Outline)
        .child(ui::icon("file-pen-line", 12., Tokens::foreground()))
        .child("Edit definition")
        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
            this.edit_definition(&context, target.clone(), window, cx);
        }));
    // The column would stretch the button.
    Some(div().flex().child(edit).into_any_element())
}

impl Inspector {
    /// "New definition" on the GitOps lists, for the provider that the list shows.
    pub(in crate::inspector) fn new_definition_button(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let data = self.gitops.inventory()?;
        let provider = match self.gitops_page.focus {
            Focus::Flux { .. } => DeliveryProvider::Flux,
            _ => DeliveryProvider::Argo,
        };
        (data.argo.is_some() || data.flux.is_some()).then(|| {
            action("new-definition", "New definition", Variant::Outline)
                .child(ui::icon("plus", 12., Tokens::foreground()))
                .child("New definition")
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.choose_definition(Some(provider), cx);
                }))
                .into_any_element()
        })
    }

    pub(in crate::inspector) fn gitops_definitions_page(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let back = area::back("Back to GitOps", Self::leave_gitops_page, cx);
        let templates = column(12.)
            .p(px(16.))
            .rounded(px(10.))
            .border_1()
            .border_color(Tokens::border())
            .bg(Tokens::card())
            .id("definition-templates")
            .test_support()
            .role(Role::Region)
            .aria_label("Templates")
            .child(
                column(4.)
                    .child(ui::heading("Start from a template", 14., 20.))
                    .child(ui::muted(ui::xs("To change or retire an existing definition, open it from Argo CD or Flux and choose Edit definition."))),
            )
            .child(self.definition_templates(None, cx));
        let body = column(16.)
            .child(templates)
            .child(self.open_definition_drafts(cx));
        area::page(
            "file-pen-line",
            "Definitions",
            self.scope.context.clone(),
            vec![back],
            body,
        )
    }

    /// One button per template. Without `provider` both providers show.
    fn definition_templates(
        &self,
        provider: Option<DeliveryProvider>,
        cx: &mut Context<Self>,
    ) -> Div {
        let templates = &self.gitops_definitions.templates;
        if let Some(error) = templates.failure() {
            let error = kubecove_lib::models::redact_sensitive_detail(&error.message);
            return failure(
                "definition-templates-error",
                format!("The templates could not be read. {error}"),
            )
            .child(
                action("definition-templates-retry", "Retry", Variant::Outline)
                    .child("Retry")
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.load_definition_templates(cx);
                    })),
            );
        }
        let Some(templates) = templates.data() else {
            return reading("definition-templates-reading", "Reading templates");
        };
        let enabled = !self.scope.context.is_empty();
        let groups = [DeliveryProvider::Argo, DeliveryProvider::Flux]
            .into_iter()
            .filter(|name| provider.is_none_or(|provider| provider == *name))
            .filter_map(|name| {
                let buttons: Vec<_> = templates
                    .iter()
                    .filter(|template| template.provider == name)
                    .map(|template| {
                        let template = template.clone();
                        button(Variant::Outline, 28., !enabled)
                            .id(SharedString::from(format!(
                                "definition-template:{}",
                                template.id
                            )))
                            .test_support()
                            .role(Role::Button)
                            .aria_label(template.label.clone())
                            .child(template.label.clone())
                            .when(enabled, |button| {
                                button.on_click(cx.listener(
                                    move |this, _: &ClickEvent, window, cx| {
                                        this.start_definition(template.clone(), window, cx);
                                    },
                                ))
                            })
                            .a11y_disabled(!enabled)
                    })
                    .collect();
                let label = model::provider_label(name);
                (!buttons.is_empty()).then(|| {
                    group(
                        format!("definition-templates:{label}"),
                        &format!("{label} templates"),
                        column(8.)
                            .child(ui::muted(ui::semibold(ui::xs(label))))
                            .child(row(8.).children(buttons)),
                    )
                })
            })
            .collect::<Vec<_>>();
        column(12.).children(groups)
    }

    fn open_definition_drafts(&self, cx: &mut Context<Self>) -> AnyElement {
        let scope = self.definition_scope(&self.scope.context);
        let mut rows = Vec::new();
        for draft in &self.gitops_definitions.drafts {
            let view = draft.view.read(cx);
            if !view.belongs_to(&self.backend, &scope) || !view.edited(cx) {
                continue;
            }
            let id = draft.id;
            let title = view.title(cx);
            let provider = view.provider.map_or("", model::provider_label);
            let kind = if view.target.is_some() {
                "Changes an existing definition"
            } else {
                "New"
            };
            let name = ui::medium(ui::xs(title.clone()))
                .id(SharedString::from(format!("definition-draft-title:{id}")))
                .test_support()
                .aria_label(title.clone());
            let open = action(
                format!("definition-draft-open:{id}"),
                format!("Open draft {title}"),
                Variant::Outline,
            )
            .child("Open")
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.open_definition(id, window, cx);
            }));
            let discard = action(
                format!("definition-draft-discard:{id}"),
                format!("Discard draft {title}"),
                Variant::Ghost,
            )
            .child("Discard")
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.discard_definition(id, window, cx);
            }));
            let content = row(8.)
                .px(px(16.))
                .py(px(10.))
                .when(!rows.is_empty(), |row| {
                    row.border_t_1().border_color(Tokens::border())
                })
                .child(
                    column(2.)
                        .flex_1()
                        .min_w(px(180.))
                        .child(name)
                        .child(ui::muted(ui::xs(format!("{provider} · {kind}")))),
                )
                .child(open)
                .child(discard);
            rows.push(item(format!("definition-draft:{id}"), title, content));
        }
        let body = if rows.is_empty() {
            area::empty(
                "gitops-definitions-empty",
                "No drafts",
                "A draft that you changed and closed is listed here.",
            )
        } else {
            column(8.)
                .child(
                    column(0.)
                        .rounded(px(10.))
                        .border_1()
                        .border_color(Tokens::border())
                        .bg(Tokens::card())
                        .id("definition-draft-list")
                        .test_support()
                        .role(Role::List)
                        .aria_label("Open drafts")
                        .children(rows),
                )
                .child(note(
                    "definition-drafts-note",
                    "Drafts stay in this window until you close it. Export one to keep it.",
                ))
                .into_any_element()
        };
        column(8.)
            .id("definition-drafts")
            .test_support()
            .role(Role::Region)
            .aria_label("Open drafts")
            .child(ui::heading("Open drafts", 14., 20.))
            .child(body)
            .into_any_element()
    }

    /// The dialog waits below the Plan dialog and shows again when that one closes.
    pub(in crate::inspector) fn gitops_definitions_dialog(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if self.launcher.open || self.plan_focus(cx).is_some() {
            self.gitops_definitions.entered = false;
            return None;
        }
        self.settle_definitions(cx);
        let (content, focus) = match self.gitops_definitions.open? {
            Open::Draft(id) => {
                let view = self.gitops_definitions.draft(id)?.clone();
                let focus = view.focus_handle(cx);
                (view.into_any_element(), focus)
            }
            Open::Choose(provider) => (
                self.definition_chooser(provider, cx).into_any_element(),
                self.gitops_definitions.focus.clone(),
            ),
        };
        if !std::mem::replace(&mut self.gitops_definitions.entered, true) {
            keyboard_focus::enter(focus.clone(), window, cx);
        }
        let dialog = ui::card()
            .id("definition-dialog")
            .test_support()
            .role(Role::Dialog)
            .aria_label("Definition draft")
            .w_full()
            .max_w(px(1024.))
            .max_h(relative(0.9))
            .p(px(16.))
            .flex()
            .flex_col()
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    this.close_definition(window, cx);
                    cx.stop_propagation();
                }
            }))
            .child(content);
        Some(
            div()
                .id("definition-overlay")
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .p(px(12.))
                .bg(gpui_kit::black().opacity(0.5))
                .occlude()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(dialog)
                .focus_trap("definition-trap", &focus)
                .into_any_element(),
        )
    }

    fn definition_chooser(
        &self,
        provider: Option<DeliveryProvider>,
        cx: &mut Context<Self>,
    ) -> Div {
        column(16.)
            .font_family(crate::theme::SANS)
            .text_color(Tokens::foreground())
            .track_focus(&self.gitops_definitions.focus)
            .child(
                column(4.)
                    .child(ui::heading("Definition draft", 14., 20.))
                    .child(note(
                        "definition-chooser-note",
                        "A draft changes nothing until you review and apply it.",
                    )),
            )
            .child(self.definition_templates(provider, cx))
            .child(
                div().flex().justify_end().child(
                    action("definition-close", "Close", Variant::Outline)
                        .child("Close")
                        .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                            this.close_definition(window, cx);
                        })),
                ),
            )
    }
}
