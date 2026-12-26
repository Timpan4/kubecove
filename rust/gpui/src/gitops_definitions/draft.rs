//! One draft of a definition: its files, its fields and the last preview (ADR 0051). A draft is
//! local and a preview only reads. Only a preview of exactly this draft can go into a review, so
//! every edit drops the preview and cancels its read.

use super::form::{self, Field, FieldType, Form};
use super::model::{self, Difference};
use crate::backend::{Backend, Read};
use crate::diagnostics::Timings;
use crate::inspector::yaml;
use gpui_kit::component::input::{EditorState, InputEvent, InputState};
use gpui_kit::{
    App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable, ScrollHandle,
    SharedString, Subscription, Task, Window,
};
use kubecove_lib::models::{
    AppError, AppErrorKind, DefinitionIntent, DefinitionIssue, DefinitionPreview,
    DefinitionRequest, DefinitionRetirementMode, DefinitionReviewRequest, DefinitionRoute,
    DefinitionState, DefinitionStateRequest, DefinitionTemplate, DeliveryProvider, PlanInputFile,
    PlanItemOutcomeState, PlanObjectRef, PlanPreview, PlanRun, PlanRunState, PlanSelectedObject,
    redact_sensitive_detail,
};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError};

/// The connection a draft belongs to. A draft is never offered in another one.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct Scope {
    pub workspace: String,
    pub context: String,
    /// The kubeconfig source.
    pub source: Option<String>,
}

pub(super) enum DraftEvent {
    Close,
    OpenParent(PlanObjectRef),
    /// The user asks for the review of the shown preview.
    Review,
}

pub(super) struct FileDraft {
    pub path: String,
    original: SharedString,
    pub editor: Entity<EditorState>,
    /// The fields of the YAML, or why it has none.
    pub form: Result<Form, String>,
    /// One input per text field, kept while the field comes and goes.
    pub inputs: HashMap<&'static str, Entity<InputState>>,
    /// Fields the user has typed in. A template starts empty, and that is not an error yet.
    pub touched: HashSet<&'static str>,
    /// The field whose last value the YAML could not take.
    pub refused: Option<&'static str>,
    subscriptions: Vec<Subscription>,
}

impl FileDraft {
    pub(super) fn text(&self, cx: &App) -> SharedString {
        self.editor.read(cx).value()
    }
}

/// The last preview's issues and the files they are about. They outlive an edit of another field.
struct Checked {
    files: Vec<PlanInputFile>,
    issues: Vec<DefinitionIssue>,
}

pub(super) struct ReadyPreview {
    pub answer: DefinitionPreview,
    /// What the answer is about. The review asks for exactly this.
    request: DefinitionRequest,
    pub differences: Vec<Difference>,
}

pub(super) enum PreviewState {
    None,
    Reading { _read: Task<()> },
    Failed(String),
    Ready(Rc<ReadyPreview>),
}

pub(super) enum Load {
    Reading { _read: Task<()> },
    Failed(String),
    Ready,
}

pub(super) enum Export {
    None,
    Writing { _write: Task<()> },
    Done(String),
    Failed(String),
}

pub(super) struct DraftView {
    backend: Arc<dyn Backend>,
    timings: Timings,
    pub scope: Scope,
    /// Absent for a new definition.
    pub target: Option<PlanSelectedObject>,
    pub provider: Option<DeliveryProvider>,
    /// The live version the draft started from.
    resource_version: Option<String>,
    pub route: Option<DefinitionRoute>,
    pub unsupported: Option<String>,
    pub load: Load,
    /// The live object has another version than the one this draft started from.
    pub live_changed: bool,
    pub files: Vec<FileDraft>,
    pub active: usize,
    /// Set while the user retires the object. The mode is `None` until one way is chosen.
    pub retirement: Option<Option<DefinitionRetirementMode>>,
    /// A connected Argo CD server that may run the generators.
    server: Option<String>,
    pub use_server: bool,
    pub preview: PreviewState,
    checked: Option<Checked>,
    pub export: Export,
    /// Why the backend refused the review, written by the read that `review_source` makes.
    refusal: Arc<Mutex<Option<String>>>,
    /// The reviewed change was applied in full, so the draft is not needed any more.
    pub done: bool,
    pub scroll: ScrollHandle,
    pub focus: FocusHandle,
}

impl EventEmitter<DraftEvent> for DraftView {}

impl Focusable for DraftView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl DraftView {
    fn empty(
        backend: Arc<dyn Backend>,
        timings: Timings,
        scope: Scope,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            backend,
            timings,
            scope,
            target: None,
            provider: None,
            resource_version: None,
            route: None,
            unsupported: None,
            load: Load::Ready,
            live_changed: false,
            files: Vec::new(),
            active: 0,
            retirement: None,
            server: None,
            use_server: false,
            preview: PreviewState::None,
            checked: None,
            export: Export::None,
            refusal: Default::default(),
            done: false,
            scroll: ScrollHandle::new(),
            focus: cx.focus_handle(),
        }
    }

    pub(super) fn from_template(
        backend: Arc<dyn Backend>,
        timings: Timings,
        scope: Scope,
        template: DefinitionTemplate,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut draft = Self::empty(backend, timings, scope, cx);
        draft.provider = Some(template.provider);
        draft.set_files(template.files, window, cx);
        draft
    }

    pub(super) fn edit(
        backend: Arc<dyn Backend>,
        timings: Timings,
        scope: Scope,
        target: PlanSelectedObject,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut draft = Self::empty(backend, timings, scope, cx);
        draft.target = Some(target);
        draft.read_live(window, cx);
        draft
    }

    pub(super) fn belongs_to(&self, backend: &Arc<dyn Backend>, scope: &Scope) -> bool {
        Arc::ptr_eq(&self.backend, backend) && self.scope == *scope
    }

    pub(super) fn title(&self, cx: &App) -> String {
        match &self.target {
            Some(target) => model::object_title(&target.object),
            None => form::draft_title(self.contents(cx)).unwrap_or_else(|| "New definition".into()),
        }
    }

    pub(super) fn edited(&self, cx: &App) -> bool {
        self.files.iter().any(|file| file.text(cx) != file.original)
    }

    fn contents(&self, cx: &App) -> Vec<PlanInputFile> {
        self.files
            .iter()
            .map(|file| PlanInputFile {
                path: file.path.clone(),
                content: file.text(cx).to_string(),
            })
            .collect()
    }

    /// Reads the live definition. An edited draft keeps its files and learns whether the object
    /// changed since.
    pub(super) fn read_live(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.target.clone() else {
            return;
        };
        self.drop_preview(cx);
        let read = self.timings.measure(
            "get_gitops_definition",
            self.backend.gitops_definition(DefinitionStateRequest {
                cluster_context: self.scope.context.clone(),
                target,
                kubeconfig_env_var: None,
            }),
        );
        self.load = Load::Reading {
            _read: cx.spawn_in(window, async move |this, cx| {
                let result = read.await;
                let _ = this.update_in(cx, |this, window, cx| this.loaded(result, window, cx));
            }),
        };
        cx.notify();
    }

    fn loaded(
        &mut self,
        result: Result<DefinitionState, AppError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.notify();
        let state = match result {
            Ok(state) => state,
            Err(error) => {
                self.load = Load::Failed(redact_sensitive_detail(&error.message));
                return;
            }
        };
        self.load = Load::Ready;
        self.provider = Some(state.provider);
        self.route = Some(state.route);
        self.unsupported = state.unsupported_reason;
        if self.edited(cx) {
            self.live_changed =
                self.resource_version.as_deref() != Some(state.resource_version.as_str());
        } else {
            self.live_changed = false;
            self.resource_version = Some(state.resource_version);
            self.set_files(state.files, window, cx);
        }
    }

    fn set_files(
        &mut self,
        files: Vec<PlanInputFile>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.active = 0;
        self.files = files
            .into_iter()
            .map(|file| {
                let editor = cx.new(|cx| yaml::viewer(file.content, window, cx));
                // The editor can store other line breaks, which are no edit.
                let original = editor.read(cx).value();
                let changed =
                    cx.subscribe_in(&editor, window, |this, editor, event, window, cx| {
                        if matches!(event, InputEvent::Change) {
                            this.yaml_edited(editor, window, cx);
                        }
                    });
                FileDraft {
                    path: file.path,
                    form: Form::read(&original),
                    original,
                    editor,
                    inputs: HashMap::new(),
                    touched: HashSet::new(),
                    refused: None,
                    subscriptions: vec![changed],
                }
            })
            .collect();
        for index in 0..self.files.len() {
            self.sync_inputs(index, window, cx);
        }
    }

    fn yaml_edited(
        &mut self,
        editor: &Entity<EditorState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.files.iter().position(|file| file.editor == *editor) else {
            return;
        };
        self.files[index].refused = None;
        self.sync_inputs(index, window, cx);
        self.drop_preview(cx);
    }

    /// Reads the fields again and gives each input the value the YAML has.
    fn sync_inputs(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let file = &mut self.files[index];
        file.form = Form::read(&file.text(cx));
        let Ok(form) = &file.form else {
            return;
        };
        for field in form.fields() {
            if !matches!(field.kind, FieldType::Text | FieldType::Duration) {
                continue;
            }
            if let Some(input) = file.inputs.get(field.id) {
                if input.read(cx).value().as_str() != field.value {
                    input.update(cx, |input, cx| {
                        input.set_value(field.value.clone(), window, cx);
                    });
                }
                continue;
            }
            let value = field.value.clone();
            let input = cx.new(|cx| InputState::new(window, cx).default_value(value));
            let id = field.id;
            file.subscriptions.push(cx.subscribe_in(
                &input,
                window,
                move |this, input, event: &InputEvent, window, cx| {
                    if matches!(event, InputEvent::Change) {
                        let value = input.read(cx).value();
                        this.write_field(input, id, &value, window, cx);
                    }
                },
            ));
            file.inputs.insert(id, input);
        }
    }

    fn write_field(
        &mut self,
        input: &Entity<InputState>,
        id: &'static str,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self
            .files
            .iter()
            .position(|file| file.inputs.get(id) == Some(input))
        else {
            return;
        };
        self.files[index].touched.insert(id);
        let text = form::write_text(&self.files[index].text(cx), id, value);
        self.write(index, id, text, window, cx);
    }

    pub(super) fn write_check(
        &mut self,
        field: &Field,
        on: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(file) = self.files.get(self.active) else {
            return;
        };
        let text = form::write_check(&file.text(cx), field, on);
        self.write(self.active, field.id, text, window, cx);
    }

    pub(super) fn write_choice(
        &mut self,
        id: &'static str,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(file) = self.files.get(self.active) else {
            return;
        };
        let text = form::write_text(&file.text(cx), id, value);
        self.write(self.active, id, text, window, cx);
    }

    /// Takes the text a field wrote. A value the YAML could not take leaves the field, so the
    /// fields never show something else than the draft has.
    fn write(
        &mut self,
        index: usize,
        id: &'static str,
        text: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let file = &mut self.files[index];
        file.refused = text.is_none().then_some(id);
        if let Some(text) = text {
            file.editor
                .update(cx, |editor, cx| editor.set_value(text, window, cx));
        }
        self.sync_inputs(index, window, cx);
        self.drop_preview(cx);
    }

    /// The preview is about something else now. Dropping its task cancels the read.
    pub(super) fn drop_preview(&mut self, cx: &mut Context<Self>) {
        self.preview = PreviewState::None;
        self.export = Export::None;
        self.refused_review().take();
        cx.notify();
    }

    fn refused_review(&self) -> std::sync::MutexGuard<'_, Option<String>> {
        self.refusal.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Back to the start of the draft, which is the live definition for an existing one.
    pub(super) fn restore(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for index in 0..self.files.len() {
            let file = &mut self.files[index];
            let original = file.original.clone();
            file.refused = None;
            file.touched.clear();
            file.editor
                .update(cx, |editor, cx| editor.set_value(original, window, cx));
            self.sync_inputs(index, window, cx);
        }
        self.checked = None;
        self.drop_preview(cx);
        if std::mem::take(&mut self.live_changed) {
            self.read_live(window, cx);
        }
    }

    /// The dialog closed. The draft keeps its files, and nothing goes on for it.
    pub(super) fn rest(&mut self, cx: &mut Context<Self>) {
        self.retirement = None;
        // Opening it again reads the live definition again.
        if matches!(self.load, Load::Reading { .. }) {
            self.load = Load::Ready;
        }
        self.drop_preview(cx);
    }

    pub(super) fn select_file(&mut self, index: usize, cx: &mut Context<Self>) {
        self.active = index.min(self.files.len().saturating_sub(1));
        cx.notify();
    }

    pub(super) fn retire(
        &mut self,
        retirement: Option<Option<DefinitionRetirementMode>>,
        cx: &mut Context<Self>,
    ) {
        self.retirement = retirement;
        self.drop_preview(cx);
    }

    /// The connected Argo CD server that can be used now. Another one, or none, turns the choice
    /// off, because the user agreed to send the draft to the one that was shown.
    pub(super) fn offer_server(&mut self, server: Option<String>, cx: &mut Context<Self>) {
        let server = server.filter(|_| self.provider == Some(DeliveryProvider::Argo));
        if self.server != server {
            self.server = server;
            if std::mem::take(&mut self.use_server) {
                self.drop_preview(cx);
            }
            cx.notify();
        }
    }

    pub(super) fn server_offered(&self) -> bool {
        self.server.is_some()
    }

    /// How the user can learn what the generators would create.
    pub(super) fn server_hint(&self) -> Option<&'static str> {
        match (self.server_offered(), self.use_server) {
            (false, _) => Some("Connect an Argo CD server to this workspace to include them."),
            (true, false) => {
                Some("Turn on Use the connected Argo CD server and preview again to include them.")
            }
            (true, true) => None,
        }
    }

    pub(super) fn set_server(&mut self, on: bool, cx: &mut Context<Self>) {
        self.use_server = on && self.server.is_some();
        self.drop_preview(cx);
    }

    /// The request for what the user sees. `None` until a way of retiring is chosen.
    fn request(&self, cx: &App) -> Option<DefinitionRequest> {
        let intent = match self.retirement {
            None if self.files.is_empty() => return None,
            None => DefinitionIntent::Change {
                files: self.contents(cx),
            },
            Some(mode) => DefinitionIntent::Retire {
                target: self.target.clone()?,
                mode: mode?,
            },
        };
        let server = self.server.clone().filter(|_| self.use_server);
        Some(DefinitionRequest {
            cluster_context: self.scope.context.clone(),
            intent,
            workspace_id: server.is_some().then(|| self.scope.workspace.clone()),
            argo_connection_id: server,
            kubeconfig_env_var: None,
        })
    }

    pub(super) fn can_preview(&self) -> bool {
        matches!(self.load, Load::Ready)
            && self.unsupported.is_none()
            && !matches!(self.preview, PreviewState::Reading { .. })
            && self.retirement != Some(None)
    }

    pub(super) fn read_preview(&mut self, cx: &mut Context<Self>) {
        let Some(request) = self.request(cx).filter(|_| self.can_preview()) else {
            return;
        };
        self.drop_preview(cx);
        let files = self.contents(cx);
        let read = self.timings.measure(
            "preview_gitops_definition",
            self.backend.preview_gitops_definition(request.clone()),
        );
        self.preview = PreviewState::Reading {
            _read: cx.spawn(async move |this, cx| {
                let result = read.await;
                let _ = this.update(cx, |this, cx| {
                    this.scroll.set_offset(Default::default());
                    this.preview = match result {
                        Ok(answer) => {
                            this.checked = Some(Checked {
                                files,
                                issues: answer.issues.clone(),
                            });
                            let differences = answer
                                .differences
                                .iter()
                                .map(|difference| model::difference(difference, &answer))
                                .collect();
                            PreviewState::Ready(Rc::new(ReadyPreview {
                                answer,
                                request,
                                differences,
                            }))
                        }
                        Err(error) => PreviewState::Failed(redact_sensitive_detail(&error.message)),
                    };
                    cx.notify();
                });
            }),
        };
        cx.notify();
    }

    pub(super) fn shown_preview(&self) -> Option<&Rc<ReadyPreview>> {
        match &self.preview {
            PreviewState::Ready(preview) => Some(preview),
            _ => None,
        }
    }

    /// Where the definition is really changed. The preview knows better than the first read.
    pub(super) fn current_route(&self) -> Option<&DefinitionRoute> {
        self.shown_preview()
            .and_then(|preview| preview.answer.route.as_ref())
            .or(self.route.as_ref())
    }

    /// The issues to show at the fields of the selected file.
    pub(super) fn issues(&self) -> HashMap<&'static str, DefinitionIssue> {
        let Some((file, checked)) = self.files.get(self.active).zip(self.checked.as_ref()) else {
            return HashMap::new();
        };
        let previewed = checked.files.iter().find(|before| before.path == file.path);
        match (&file.form, previewed) {
            (Ok(form), Some(previewed)) => {
                form::field_issues(form, &previewed.content, &checked.issues)
            }
            _ => HashMap::new(),
        }
    }

    /// Reads the review of the shown preview, for the shared Plan view. The backend refuses
    /// another set of targets than the one the user read.
    pub(super) fn review_source(
        &self,
    ) -> Option<impl Fn(&dyn Backend) -> Read<PlanPreview> + use<>> {
        let preview = self.shown_preview()?;
        let request = DefinitionReviewRequest {
            definition: preview.request.clone(),
            target_digest: preview.answer.target_digest.clone(),
        };
        let refusal = self.refusal.clone();
        Some(move |backend: &dyn Backend| -> Read<PlanPreview> {
            let read = backend.review_gitops_definition(request.clone());
            let refusal = refusal.clone();
            Box::pin(async move {
                match read.await {
                    Ok(review) => Ok(review.plan),
                    Err(error) => {
                        if error.kind == AppErrorKind::Validation {
                            *refusal.lock().unwrap_or_else(PoisonError::into_inner) =
                                Some(redact_sensitive_detail(&error.message));
                        }
                        Err(error)
                    }
                }
            })
        })
    }

    /// The backend found another state than the preview shows, so the preview is wrong now.
    pub(super) fn take_refusal(&mut self, cx: &mut Context<Self>) {
        let refusal = self.refused_review().take();
        if let Some(message) = refusal {
            self.drop_preview(cx);
            self.preview = PreviewState::Failed(message);
        }
    }

    /// The review is used, and the preview describes the state before the run.
    pub(super) fn plan_started(&mut self, cx: &mut Context<Self>) {
        self.drop_preview(cx);
    }

    pub(super) fn plan_finished(&mut self, run: &PlanRun, cx: &mut Context<Self>) {
        self.done = run.state == PlanRunState::Completed
            && run.items.iter().all(|item| {
                matches!(
                    item.state,
                    PlanItemOutcomeState::Applied | PlanItemOutcomeState::Unchanged
                )
            });
        cx.notify();
    }

    pub(super) fn export_files(&mut self, cx: &mut Context<Self>) {
        let Some(preview) = self.shown_preview() else {
            return;
        };
        if matches!(self.export, Export::Writing { .. }) || preview.answer.files.is_empty() {
            return;
        }
        let files = preview.answer.files.clone();
        let names = files
            .iter()
            .map(|file| file.path.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        let write = self.backend.export_gitops_definitions(files);
        self.export = Export::Writing {
            _write: cx.spawn(async move |this, cx| {
                let result = write.await;
                let _ = this.update(cx, |this, cx| {
                    this.export = match result {
                        Ok(true) => Export::Done(format!("Exported {names}")),
                        Ok(false) => Export::None,
                        Err(error) => Export::Failed(redact_sensitive_detail(&error.message)),
                    };
                    cx.notify();
                });
            }),
        };
        cx.notify();
    }
}
