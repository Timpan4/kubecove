//! Definitions of Argo CD and Flux objects (ADR 0051): the Definitions page, the "Definition
//! draft" dialog, and its entries on the GitOps lists and in the details.
//!
//! `inspector.rs` declares this file with `#[path]`, so `super` is `crate::inspector`. A module of
//! its own needs a path too: `#[path = "gitops_definitions/name.rs"] mod name;`.

#[path = "gitops_definitions/draft.rs"]
mod draft;
#[path = "gitops_definitions/form.rs"]
mod form;
#[path = "gitops_definitions/model.rs"]
mod model;
#[path = "gitops_definitions/page.rs"]
mod page;
#[path = "gitops_definitions/parts.rs"]
mod parts;
#[path = "gitops_definitions/preview_view.rs"]
mod preview_view;
#[path = "gitops_definitions/view.rs"]
mod view;
#[path = "gitops_definitions/yaml_text.rs"]
mod yaml_text;

pub(super) use page::edit_button;

use super::request::Query;
use super::{Inspector, Page};
use crate::gitops_surface::Focus;
use crate::plans::PlanSource;
use draft::{DraftEvent, DraftView, Scope};
use gpui_kit::{AppContext, Context, Entity, FocusHandle, Subscription, Window};
use kubecove_lib::models::{
    DefinitionTemplate, DeliveryProvider, PlanKind, PlanObjectRef, PlanRun, PlanSelectedObject,
};
use std::rc::Rc;

/// Drafts live in this window only. Nothing about them is stored.
pub(super) struct GitopsDefinitions {
    templates: Query<Vec<DefinitionTemplate>>,
    drafts: Vec<Draft>,
    last_id: u64,
    open: Option<Open>,
    /// Focus moved into the dialog since it was shown.
    entered: bool,
    /// Holds the focus while the dialog asks for a template.
    focus: FocusHandle,
    /// The draft whose review the Plan dialog shows or runs.
    reviewing: Option<u64>,
}

struct Draft {
    id: u64,
    view: Entity<DraftView>,
    _events: Subscription,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Open {
    /// Asks for a template, of one provider or of both.
    Choose(Option<DeliveryProvider>),
    Draft(u64),
}

impl GitopsDefinitions {
    pub(super) fn new(_window: &mut Window, cx: &mut Context<Inspector>) -> Self {
        Self {
            templates: Query::default(),
            drafts: Vec::new(),
            last_id: 0,
            open: None,
            entered: false,
            focus: cx.focus_handle(),
            reviewing: None,
        }
    }

    fn draft(&self, id: u64) -> Option<&Entity<DraftView>> {
        self.drafts
            .iter()
            .find(|draft| draft.id == id)
            .map(|draft| &draft.view)
    }

    fn show(&mut self, open: Open) {
        self.open = Some(open);
        self.entered = false;
    }

    /// Dropping the view also cancels its reads.
    fn forget(&mut self, id: u64) {
        self.drafts.retain(|draft| draft.id != id);
        if self.open == Some(Open::Draft(id)) {
            self.open = None;
        }
    }
}

impl Inspector {
    /// Called by `sync_areas`: reads the templates when the page shows.
    pub(super) fn sync_gitops_definitions(&mut self, cx: &mut Context<Self>) {
        if self.page == Page::GitOps && self.gitops_page.focus == Focus::Definitions {
            self.load_definition_templates(cx);
        }
    }

    fn load_definition_templates(&mut self, cx: &mut Context<Self>) {
        let templates = &mut self.gitops_definitions.templates;
        if templates.data().is_some() || templates.fetching() {
            return;
        }
        templates.clear_failure();
        let read = self.timings.measure(
            "list_gitops_definition_templates",
            self.backend.gitops_definition_templates(),
        );
        self.gitops_definitions
            .templates
            .start(cx.spawn(async move |this, cx| {
                let result = read.await;
                let _ = this.update(cx, |this, cx| {
                    this.gitops_definitions.templates.settle(result);
                    cx.notify();
                });
            }));
        cx.notify();
    }

    /// The connection in use now, for drafts of `context`.
    fn definition_scope(&self, context: &str) -> Scope {
        Scope {
            workspace: self.argo_workspace_id(),
            context: context.to_owned(),
            source: self.argo_source_key().map(str::to_owned),
        }
    }

    fn choose_definition(&mut self, provider: Option<DeliveryProvider>, cx: &mut Context<Self>) {
        self.load_definition_templates(cx);
        self.gitops_definitions.show(Open::Choose(provider));
        cx.notify();
    }

    fn start_definition(
        &mut self,
        template: DefinitionTemplate,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let scope = self.definition_scope(&self.scope.context);
        let (backend, timings) = (self.backend.clone(), self.timings.clone());
        let view =
            cx.new(|cx| DraftView::from_template(backend, timings, scope, template, window, cx));
        self.host_definition(view, window, cx);
    }

    /// Opens the live definition, or the draft of it that was left open earlier.
    fn edit_definition(
        &mut self,
        context: &str,
        target: PlanSelectedObject,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let scope = self.definition_scope(context);
        let kept = self.gitops_definitions.drafts.iter().find(|draft| {
            let view = draft.view.read(cx);
            view.belongs_to(&self.backend, &scope) && view.target.as_ref() == Some(&target)
        });
        if let Some(id) = kept.map(|draft| draft.id) {
            self.open_definition(id, window, cx);
            return;
        }
        let (backend, timings) = (self.backend.clone(), self.timings.clone());
        let view = cx.new(|cx| DraftView::edit(backend, timings, scope, target, window, cx));
        self.host_definition(view, window, cx);
    }

    fn host_definition(
        &mut self,
        view: Entity<DraftView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let state = &mut self.gitops_definitions;
        state.last_id += 1;
        let id = state.last_id;
        let events = cx.subscribe_in(
            &view,
            window,
            move |this, _, event: &DraftEvent, window, cx| {
                this.definition_event(id, event, window, cx);
            },
        );
        state.drafts.push(Draft {
            id,
            view,
            _events: events,
        });
        state.show(Open::Draft(id));
        cx.notify();
    }

    /// Opens a draft again. The live object can have changed since.
    fn open_definition(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.gitops_definitions.draft(id).cloned() else {
            return;
        };
        view.update(cx, |view, cx| view.read_live(window, cx));
        self.gitops_definitions.show(Open::Draft(id));
        cx.notify();
    }

    fn discard_definition(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.gitops_definitions.forget(id);
        // The button that did this is gone now.
        self.focus.focus(window, cx);
        cx.notify();
    }

    /// Closes the dialog. Only an edited draft is kept, and nothing is read for it any more.
    fn close_definition(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(Open::Draft(id)) = self.gitops_definitions.open.take()
            && let Some(view) = self.gitops_definitions.draft(id).cloned()
        {
            if view.read(cx).edited(cx) {
                view.update(cx, |view, cx| view.rest(cx));
            } else {
                self.gitops_definitions.forget(id);
            }
        }
        self.recover_focus(window, cx);
        cx.notify();
    }

    fn definition_event(
        &mut self,
        id: u64,
        event: &DraftEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            DraftEvent::Close => self.close_definition(window, cx),
            DraftEvent::OpenParent(parent) => self.open_definition_parent(id, parent, window, cx),
            DraftEvent::Review => self.review_definition(id, window, cx),
        }
    }

    fn open_definition_parent(
        &mut self,
        id: u64,
        parent: &PlanObjectRef,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let resource = self
            .gitops_definitions
            .draft(id)
            .and_then(|view| model::parent_resource(parent, &view.read(cx).scope.context));
        if let Some(resource) = resource {
            self.close_definition(window, cx);
            self.open_resource_on(resource, None, window, cx);
        }
    }

    /// Hands the shown preview to the shared Plan dialog, which reads the review and starts it.
    fn review_definition(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.gitops_definitions.draft(id) else {
            return;
        };
        let view = view.read(cx);
        let subject = if view.retirement.is_some() {
            "retirement"
        } else {
            "definition change"
        };
        let Some(source) = view.review_source() else {
            return;
        };
        // The backend always stops a definition Plan at the first failure.
        let source: PlanSource = Rc::new(move |backend, _| source(backend));
        if self.open_plan_from(subject, source, window, cx) {
            self.gitops_definitions.reviewing = Some(id);
        }
    }

    /// A Plan of any kind started. The review of a draft is used up then.
    pub(super) fn definition_plan_started(&mut self, cx: &mut Context<Self>) {
        let state = &self.gitops_definitions;
        if let Some(view) = state.reviewing.and_then(|id| state.draft(id)).cloned() {
            view.update(cx, |view, cx| view.plan_started(cx));
        }
    }

    /// `run` is absent when the answer to the start was lost. The draft then stays.
    pub(super) fn definition_plan_finished(
        &mut self,
        run: Option<PlanRun>,
        cx: &mut Context<Self>,
    ) {
        let reviewing = self.gitops_definitions.reviewing.take();
        let Some(run) = run.filter(|run| run.kind == PlanKind::GitOpsDefinition) else {
            return;
        };
        if let Some(view) = reviewing
            .and_then(|id| self.gitops_definitions.draft(id))
            .cloned()
        {
            view.update(cx, |view, cx| view.plan_finished(&run, cx));
        }
        self.load_gitops(true, cx);
    }

    /// Runs before the dialog shows without a Plan on top of it. Closes the dialog when its draft
    /// was applied or belongs to another connection.
    fn settle_definitions(&mut self, cx: &mut Context<Self>) {
        let done: Vec<_> = self
            .gitops_definitions
            .drafts
            .iter()
            .filter(|draft| draft.view.read(cx).done)
            .map(|draft| draft.id)
            .collect();
        for id in done {
            self.gitops_definitions.forget(id);
        }
        let Some(Open::Draft(id)) = self.gitops_definitions.open else {
            return;
        };
        let Some(view) = self.gitops_definitions.draft(id).cloned() else {
            return;
        };
        let context = view.read(cx).scope.context.clone();
        let scope = self.definition_scope(&context);
        if !view.read(cx).belongs_to(&self.backend, &scope) {
            self.gitops_definitions.open = None;
            return;
        }
        // The connection in use is the one of the workspace's selected context.
        let server = (context == self.scope.context)
            .then(|| self.argo_connection_id())
            .flatten()
            // A saved choice keeps its ID while its server is disconnected.
            .filter(|_| self.argo_connection_unavailable().is_none());
        view.update(cx, |view, cx| {
            view.take_refusal(cx);
            view.offer_server(server, cx);
        });
    }
}
