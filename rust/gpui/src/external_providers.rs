//! Connections to metrics and cost services (ADRs 0052 and 0053): the "External providers"
//! settings category, and the "Metrics providers" dialog that the metric history and the cost view
//! open for their own context. Both show the same panel. A secret goes to Rust once and never
//! comes back.
//!
//! `inspector.rs` declares this file with `#[path]`, so `super` is `crate::inspector`. A module of
//! its own needs a path too.

#[path = "external_providers/controls.rs"]
pub(super) mod controls;
#[path = "external_providers/form.rs"]
mod form;
#[path = "external_providers/view.rs"]
mod view;

use super::request::{InFlight, Query};
use super::{Inspector, keyboard_focus};
use crate::backend::Read;
use form::Form;
use gpui_kit::{Context, FocusHandle, Window};
use kubecove_lib::models::{
    AppError, ExternalProviderCheck, ExternalProviderKind, ExternalProviderList,
    ExternalProviderListRequest, ExternalProviderProfile, ExternalProviderRequest,
};
use std::collections::HashMap;
use std::rc::Rc;

enum Check {
    Running { _read: InFlight },
    Settled(Result<ExternalProviderCheck, AppError>),
}

pub(super) struct ExternalProviders {
    /// The context whose providers show. Empty without a workspace.
    context: String,
    /// What the panel lets the user choose between. A provider belongs to exactly one context.
    contexts: Vec<String>,
    list: Query<ExternalProviderList>,
    /// The last check of each provider, by its ID.
    checks: HashMap<String, Check>,
    form: Option<Form>,
    /// Why the last save or removal failed.
    error: Option<String>,
    /// The save or removal on its way. Closing the panel does not cancel it, because the backend
    /// may already have stored it.
    writing: Option<Rc<()>>,
    dialog: bool,
    dialog_focus: FocusHandle,
    /// Where focus returns when the dialog closes.
    return_focus: Option<FocusHandle>,
}

impl ExternalProviders {
    pub(super) fn new(_window: &mut Window, cx: &mut Context<Inspector>) -> Self {
        Self {
            context: String::new(),
            contexts: Vec::new(),
            list: Query::default(),
            checks: HashMap::new(),
            form: None,
            error: None,
            writing: None,
            dialog: false,
            dialog_focus: cx.focus_handle(),
            return_focus: None,
        }
    }

    /// Starts over for `context`. A write of the same context stays in flight.
    fn show(&mut self, context: String) {
        if self.context != context {
            self.writing = None;
        }
        self.context = context;
        self.list = Query::default();
        self.checks.clear();
        self.form = None;
        self.error = None;
    }
}

/// The provider to read from: the wanted one while it is registered, else the first of its kind.
pub(super) fn chosen<'a>(
    list: &'a ExternalProviderList,
    kind: ExternalProviderKind,
    wanted: Option<&str>,
) -> Option<&'a ExternalProviderProfile> {
    let mut usable = list
        .providers
        .iter()
        .filter(|provider| provider.kind == kind);
    usable
        .clone()
        .find(|provider| Some(provider.id.as_str()) == wanted)
        .or_else(|| usable.next())
}

impl Inspector {
    /// Runs each time Settings opens. Settings can open without a workspace.
    pub(super) fn initialize_external_providers(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (context, contexts) = if self.workspace_open() {
            (self.scope.context.clone(), self.workspace_contexts())
        } else {
            Default::default()
        };
        let panel = &mut self.settings.external_providers;
        panel.dialog = false;
        panel.contexts = contexts;
        panel.show(context);
        self.load_external_providers(cx);
    }

    /// Forgets what another server or kubeconfig source reported.
    pub(super) fn reset_external_providers(&mut self) {
        let panel = &mut self.settings.external_providers;
        panel.dialog = false;
        panel.contexts.clear();
        panel.show(String::new());
        self.reset_cost_allocation();
    }

    /// Opens the dialog for the context of the section it was opened from.
    pub(super) fn open_external_providers(
        &mut self,
        context: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let panel = &mut self.settings.external_providers;
        panel.contexts = vec![context.clone()];
        panel.show(context);
        panel.dialog = true;
        panel.return_focus = window.focused(cx);
        keyboard_focus::enter(panel.dialog_focus.clone(), window, cx);
        self.load_external_providers(cx);
        cx.notify();
    }

    /// A half-written provider was meant for the other context, so its form closes.
    fn choose_providers_context(&mut self, context: String, cx: &mut Context<Self>) {
        self.settings.external_providers.show(context);
        self.load_external_providers(cx);
    }

    fn close_external_providers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let panel = &mut self.settings.external_providers;
        panel.dialog = false;
        // It can hold a secret that was typed and not sent.
        panel.form = None;
        match panel.return_focus.take() {
            Some(focus) => focus.focus(window, cx),
            None => self.focus.focus(window, cx),
        }
        cx.notify();
    }

    fn load_external_providers(&mut self, cx: &mut Context<Self>) {
        let context = self.settings.external_providers.context.clone();
        if context.is_empty() {
            return;
        }
        let read = self.list_providers(context);
        let task = cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                this.settings.external_providers.list.settle(result);
                cx.notify();
            });
        });
        self.settings.external_providers.list.start(task);
        cx.notify();
    }

    /// The registered providers of `context`. The read contacts none of them.
    pub(super) fn list_providers(&self, context: String) -> Read<ExternalProviderList> {
        let request = ExternalProviderListRequest {
            cluster_context: context,
            kubeconfig_env_var: self.session_env_var(),
        };
        self.timings.measure(
            "list_external_providers",
            self.backend.external_providers(request),
        )
    }

    fn provider_request(&self, id: String) -> ExternalProviderRequest {
        ExternalProviderRequest {
            provider_id: id,
            cluster_context: self.settings.external_providers.context.clone(),
            kubeconfig_env_var: self.session_env_var(),
        }
    }

    fn check_external_provider(&mut self, id: String, cx: &mut Context<Self>) {
        let request = self.provider_request(id.clone());
        let read = self.timings.measure(
            "check_external_provider",
            self.backend.check_external_provider(request),
        );
        let key = id.clone();
        let task = cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                let checks = &mut this.settings.external_providers.checks;
                checks.insert(key, Check::Settled(result));
                cx.notify();
            });
        });
        let check = Check::Running { _read: task.into() };
        self.settings.external_providers.checks.insert(id, check);
        cx.notify();
    }

    fn remove_external_provider(
        &mut self,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.settings.external_providers.writing.is_some() {
            return;
        }
        let request = self.provider_request(id.clone());
        let read = self.timings.measure(
            "remove_external_provider",
            self.backend.remove_external_provider(request),
        );
        self.settings.external_providers.checks.remove(&id);
        self.write_external_providers(read, |_| {}, window, cx);
    }

    fn save_external_provider(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let source = self.session_env_var();
        let panel = &mut self.settings.external_providers;
        if panel.writing.is_some() {
            return;
        }
        let Some(form) = &mut panel.form else {
            return;
        };
        let request = match form.request(&panel.context, source, cx) {
            Ok(request) => request,
            Err(problem) => {
                panel.error = Some(problem.to_owned());
                cx.notify();
                return;
            }
        };
        // Also after a failure: the field never keeps a secret that was sent.
        form.clear_secret(window, cx);
        let read = self.timings.measure(
            "save_external_provider",
            self.backend.save_external_provider(request),
        );
        self.write_external_providers(read, |panel| panel.form = None, window, cx);
    }

    /// Follows a save or removal to its end. The list is read again also after a failure, because
    /// a lost answer does not say whether the change was stored.
    fn write_external_providers<T: 'static>(
        &mut self,
        write: Read<T>,
        succeeded: impl FnOnce(&mut ExternalProviders) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let token = Rc::new(());
        let panel = &mut self.settings.external_providers;
        panel.error = None;
        panel.writing = Some(token.clone());
        let context = panel.context.clone();
        cx.spawn_in(window, async move |this, cx| {
            let result = write.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let panel = &mut this.settings.external_providers;
                let current = panel
                    .writing
                    .as_ref()
                    .is_some_and(|writing| Rc::ptr_eq(writing, &token));
                if current {
                    panel.writing = None;
                    match result {
                        Ok(_) => {
                            succeeded(panel);
                            // The pressed button is gone.
                            if panel.dialog {
                                panel.dialog_focus.focus(window, cx);
                            }
                        }
                        Err(error) => panel.error = Some(error.message),
                    }
                }
                if panel.context == context {
                    this.load_external_providers(cx);
                }
                this.history_providers_changed(&context, cx);
                this.cost_providers_changed(&context, cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}
