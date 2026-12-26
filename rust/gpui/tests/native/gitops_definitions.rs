//! Failure modes: a preview or review of another draft than the one that shows, a change offered
//! for a definition that something else owns, unknown targets that read as none, a read that goes
//! on after the dialog closed, an editor that the keyboard cannot leave, and a draft sent to an
//! Argo CD server that is no longer connected.
use crate::argo::{scroll, step};
use crate::*;
use gpui_kit::AnyWindowHandle;
use gpui_kit::test::TestQueryExt;
use kubecove_lib::models::{
    DefinitionIntent, DefinitionPreview, DefinitionRequest, DefinitionReview,
    DefinitionReviewRequest, DefinitionState, DefinitionStateRequest,
};
use std::sync::atomic::AtomicUsize;
use tokio::sync::oneshot;

const FILE: &str = "applicationset-tenants.yaml";
const DEFINITION: &str = "apiVersion: argoproj.io/v1alpha1\nkind: ApplicationSet\nmetadata:\n  name: tenants\n  namespace: argocd\nspec:\n  generators:\n    - git:\n        revision: main\n";
const REFUSED: &str = "The affected objects changed since the preview. Preview the change again.";
const NEEDS_SERVER: &str = "The git generator needs a connected Argo CD server, so the Applications it would generate are not known.";

#[derive(Default)]
pub(crate) struct DefinitionControls {
    enabled: AtomicBool,
    /// Another object generates the definition.
    generated: AtomicBool,
    /// Fields of the next previews that differ from a complete one.
    differs: Mutex<serde_json::Map<String, serde_json::Value>>,
    /// Holds the answer to the next preview.
    gate: Mutex<Option<oneshot::Receiver<()>>>,
    previews: Mutex<Vec<DefinitionRequest>>,
    reviews: Mutex<Vec<DefinitionReviewRequest>>,
    /// Previews that were dropped before they answered.
    cancelled: Arc<AtomicUsize>,
}

/// Counts a preview that is dropped before it answers.
struct Waiting(Option<Arc<AtomicUsize>>);

impl Drop for Waiting {
    fn drop(&mut self) {
        if let Some(cancelled) = &self.0 {
            cancelled.fetch_add(1, Ordering::SeqCst);
        }
    }
}

impl DefinitionControls {
    pub(crate) fn rows(&self, context: &str) -> Option<Vec<ResourceSummary>> {
        self.enabled.load(Ordering::SeqCst).then(|| {
            let row = json!({
                "kind": "ApplicationSet", "apiVersion": "argoproj.io/v1alpha1", "cluster": context,
                "name": "tenants", "namespace": "argocd", "age": "1d", "dynamic": true,
                "uid": "uid-tenants",
            });
            vec![serde_json::from_value(row).unwrap()]
        })
    }

    fn route(&self) -> serde_json::Value {
        if self.generated.load(Ordering::SeqCst) {
            json!({
                "kind": "generated", "message": "ApplicationSet argocd/root generates it.",
                "parent": {
                    "apiVersion": "argoproj.io/v1alpha1", "kind": "ApplicationSet",
                    "namespace": "argocd", "name": "root",
                },
            })
        } else {
            json!({ "kind": "direct", "message": "Nothing else manages it." })
        }
    }

    pub(crate) fn state(&self, request: DefinitionStateRequest) -> Read<DefinitionState> {
        let state = json!({
            "provider": "argo", "target": request.target, "resourceVersion": "41",
            "route": self.route(), "files": [{ "path": FILE, "content": DEFINITION }],
        });
        Box::pin(async move { Ok(serde_json::from_value(state).unwrap()) })
    }

    pub(crate) fn preview(&self, request: DefinitionRequest) -> Read<DefinitionPreview> {
        let DefinitionIntent::Change { files } = &request.intent else {
            panic!("only changes are scripted");
        };
        let mut preview = json!({
            "provider": "argo", "clusterContext": request.cluster_context, "inputDigest": "input",
            "targetDigest": "targets", "issues": [], "targets": [], "targetsComplete": true,
            "differences": [], "inputs": [], "partial": [], "steps": [], "files": files,
            "route": self.route(),
        });
        for (key, value) in self.differs.lock().unwrap().iter() {
            preview[key] = value.clone();
        }
        self.previews.lock().unwrap().push(request);
        let gate = self.gate.lock().unwrap().take();
        let waiting = Waiting(Some(self.cancelled.clone()));
        Box::pin(async move {
            // Moves the whole guard in, so it drops with the read.
            let mut waiting = waiting;
            if let Some(gate) = gate {
                let _ = gate.await;
            }
            waiting.0 = None;
            Ok(serde_json::from_value(preview).unwrap())
        })
    }

    pub(crate) fn review(&self, request: DefinitionReviewRequest) -> Read<DefinitionReview> {
        self.reviews.lock().unwrap().push(request);
        Box::pin(async { Err(AppError::new(REFUSED, AppErrorKind::Validation)) })
    }

    fn sent(&self) -> usize {
        self.previews.lock().unwrap().len()
    }

    fn cancelled(&self) -> usize {
        self.cancelled.load(Ordering::SeqCst)
    }
}

macro_rules! controlled {
    () => {
        fn gitops_definition(
            &self,
            request: kubecove_lib::models::DefinitionStateRequest,
        ) -> Read<kubecove_lib::models::DefinitionState> {
            self.gitops_definitions.state(request)
        }
        fn preview_gitops_definition(
            &self,
            request: kubecove_lib::models::DefinitionRequest,
        ) -> Read<kubecove_lib::models::DefinitionPreview> {
            self.gitops_definitions.preview(request)
        }
        fn review_gitops_definition(
            &self,
            request: kubecove_lib::models::DefinitionReviewRequest,
        ) -> Read<kubecove_lib::models::DefinitionReview> {
            self.gitops_definitions.review(request)
        }
    };
}
pub(crate) use controlled;

fn click(cx: &mut TestAppContext, h: AnyWindowHandle, id: &'static str) {
    step(cx, h, |w, cx| w.click(id, cx));
}

fn label(cx: &mut TestAppContext, h: AnyWindowHandle, id: &'static str) -> Option<String> {
    let mut label = None;
    step(cx, h, |w, _| {
        label = w
            .try_find(id)
            .map(|element| element.label().unwrap_or_default().to_owned());
    });
    label
}

fn edit_button(cx: &mut TestAppContext, h: AnyWindowHandle) {
    step(cx, h, |w, cx| {
        scroll::reveal(w, "detail-body", "edit-definition", cx);
        w.click("edit-definition", cx);
    });
}

/// Opens the draft of the live ApplicationSet.
fn opened(cx: &mut TestAppContext, backend: &Arc<Controlled>) -> AnyWindowHandle {
    let definitions = &backend.gitops_definitions;
    definitions.enabled.store(true, Ordering::SeqCst);
    let h = open(cx, backend.clone());
    click(cx, h, "resource:ApplicationSet:argocd:tenants:mock-dev");
    edit_button(cx, h);
    assert_eq!(
        label(cx, h, "definition-dialog").as_deref(),
        Some("Definition draft")
    );
    h
}

fn yaml(cx: &mut TestAppContext, h: AnyWindowHandle) -> String {
    let mut text = String::new();
    step(cx, h, |w, _| {
        let editor = w.find_by_label("Definition YAML");
        text = editor.value().unwrap_or_default().to_owned();
    });
    text
}

fn edit(cx: &mut TestAppContext, h: AnyWindowHandle, revision: &str) {
    let text = DEFINITION.replace("revision: main", &format!("revision: {revision}"));
    step(cx, h, |w, cx| {
        scroll::reveal(w, "definition-scroll", "definition-yaml", cx);
        w.click("definition-yaml", cx);
        w.press("secondary-a", cx);
        w.input(&text, cx);
    });
    assert_eq!(yaml(cx, h), text);
}

#[gpui_kit::test]
fn an_edit_drops_the_preview_and_its_late_answer(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    let h = opened(cx, &backend);
    edit(cx, h, "one");
    let (send, gate) = oneshot::channel();
    *backend.gitops_definitions.gate.lock().unwrap() = Some(gate);
    click(cx, h, "definition-preview-button");
    assert_eq!(backend.gitops_definitions.sent(), 1);
    edit(cx, h, "two");
    // The answer is about the first edit.
    let _ = send.send(());
    cx.run_until_parked();
    assert_eq!(backend.gitops_definitions.cancelled(), 1);
    assert_eq!(label(cx, h, "definition-preview"), None);

    click(cx, h, "definition-preview-button");
    assert!(label(cx, h, "definition-review").is_some());
    assert!(label(cx, h, "definition-export").is_some());
    edit(cx, h, "three");
    for id in [
        "definition-preview",
        "definition-review",
        "definition-export",
    ] {
        assert_eq!(label(cx, h, id), None, "{id} outlived an edit");
    }
}

#[gpui_kit::test]
fn a_refused_review_takes_its_preview_away(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    let h = opened(cx, &backend);
    edit(cx, h, "release");
    click(cx, h, "definition-preview-button");
    click(cx, h, "definition-review");
    assert_eq!(label(cx, h, "plan-error").as_deref(), Some(REFUSED));
    {
        let previewed = backend.gitops_definitions.previews.lock().unwrap();
        let reviewed = backend.gitops_definitions.reviews.lock().unwrap();
        assert_eq!(reviewed.len(), 1);
        assert_eq!(reviewed[0].definition, previewed[0]);
        assert_eq!(reviewed[0].target_digest, "targets");
    }
    step(cx, h, |w, cx| w.press("escape", cx));
    // The draft is back with its edit, and the outdated preview is gone.
    assert_eq!(
        label(cx, h, "definition-preview-error").as_deref(),
        Some(REFUSED)
    );
    assert_eq!(label(cx, h, "definition-review"), None);
    assert!(yaml(cx, h).contains("revision: release"));
}

#[gpui_kit::test]
fn a_generated_definition_can_be_exported_but_not_reviewed(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    let generated = &backend.gitops_definitions.generated;
    generated.store(true, Ordering::SeqCst);
    let h = opened(cx, &backend);
    assert_eq!(
        label(cx, h, "definition-open-parent").as_deref(),
        Some("Open ApplicationSet argocd/root")
    );
    edit(cx, h, "release");
    click(cx, h, "definition-preview-button");
    assert!(label(cx, h, "definition-export").is_some());
    assert_eq!(label(cx, h, "definition-review"), None);
}

#[gpui_kit::test]
fn unknown_targets_show_their_reason_and_no_review(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    let differs = json!({
        "targetsComplete": false,
        "generation": { "evaluator": "needsServer", "message": NEEDS_SERVER },
        "partial": [{ "kind": "needsServer", "message": NEEDS_SERVER }],
        "differences": [{
            "basis": "localRender", "beforeYaml": "a: 1\n", "afterYaml": "a: 2\n",
            "withheldReason": "The generated Applications are not known.",
            "object": {
                "apiVersion": "argoproj.io/v1alpha1", "kind": "Application",
                "namespace": "argocd", "name": "tenant-a",
            },
        }],
    });
    *backend.gitops_definitions.differs.lock().unwrap() = differs.as_object().unwrap().clone();
    let h = opened(cx, &backend);
    edit(cx, h, "release");
    click(cx, h, "definition-preview-button");
    assert_eq!(
        label(cx, h, "definition-preview-status").as_deref(),
        Some("Partial preview")
    );
    let note = label(cx, h, "definition-note:Affected objects").expect("the gap has a reason");
    assert!(note.contains(NEEDS_SERVER), "{note}");
    assert_eq!(
        label(cx, h, "definition-difference-withheld:0").as_deref(),
        Some("The generated Applications are not known.")
    );
    assert_eq!(label(cx, h, "definition-difference-patch:0"), None);
    step(cx, h, |w, cx| {
        assert_eq!(w.find("definition-review").disabled(), Some(true));
        w.click("definition-review", cx);
    });
    assert!(
        backend
            .gitops_definitions
            .reviews
            .lock()
            .unwrap()
            .is_empty()
    );
}

#[gpui_kit::test]
fn closing_cancels_the_preview_and_keeps_only_an_edited_draft(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    let h = opened(cx, &backend);
    let (_send, gate) = oneshot::channel();
    *backend.gitops_definitions.gate.lock().unwrap() = Some(gate);
    click(cx, h, "definition-preview-button");
    click(cx, h, "definition-close");
    assert_eq!(label(cx, h, "definition-dialog"), None);
    assert_eq!(backend.gitops_definitions.cancelled(), 1);

    edit_button(cx, h);
    assert_eq!(yaml(cx, h), DEFINITION);
    edit(cx, h, "release");
    click(cx, h, "definition-close");
    edit_button(cx, h);
    assert!(yaml(cx, h).contains("revision: release"));
}

#[gpui_kit::test]
fn the_keyboard_leaves_the_editor_and_reaches_the_preview(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    let h = opened(cx, &backend);
    edit(cx, h, "release");
    let text = yaml(cx, h);
    // Tab indents in the editor. Escape leaves it and does not close the dialog.
    step(cx, h, |w, cx| w.press("escape", cx));
    assert!(label(cx, h, "definition-dialog").is_some());
    let mut passed = Vec::new();
    loop {
        let mut id = None;
        step(cx, h, |w, cx| {
            id = kubecove_gpui::focused_control(w, cx).map(|id| id.to_string());
        });
        if id.as_deref() == Some("definition-preview-button") {
            break;
        }
        assert!(passed.len() < 60, "Tab never reached Preview: {passed:?}");
        passed.push(id);
        step(cx, h, |w, cx| w.press("tab", cx));
    }
    step(cx, h, |w, cx| w.press("enter", cx));
    assert_eq!(backend.gitops_definitions.sent(), 1);
    assert_eq!(yaml(cx, h), text);
}

/// Whether a draft offers the server of a saved profile that the user picked for the workspace. A
/// remembered profile reconnects at the start, and another one stays disconnected.
fn offers_saved_server(cx: &mut TestAppContext, remembered: bool) -> bool {
    use kubecove_gpui::preferences::{ArgoProfile, ConnectionPreference, Endpoint};
    let backend = Arc::new(Controlled::default());
    {
        let mut document = backend.argo.document.lock().unwrap();
        // The startup workspace can be saved already or not.
        for workspace in ["1", "native-session"] {
            let id = format!("saved-{workspace}");
            document.preferences.argo_profiles.push(ArgoProfile {
                id: id.clone(),
                endpoint: Endpoint::ExternalHttps {
                    url: "https://argocd.example.test".into(),
                },
                cluster_context: Some("mock-dev".into()),
                workspace_id: Some(workspace.into()),
                kubeconfig_source_key: Some("kubeconfigSource=active".into()),
                remember_credential: remembered,
            });
            document.preferences.argo_connection_preferences.insert(
                workspace.into(),
                ConnectionPreference::Connected { profile_id: id },
            );
        }
    }
    let h = opened(cx, &backend);
    label(cx, h, "definition-use-server").is_some()
}

#[gpui_kit::test]
fn a_picked_server_is_offered_while_it_is_connected(cx: &mut TestAppContext) {
    assert!(offers_saved_server(cx, true));
}

#[gpui_kit::test]
fn a_picked_server_that_is_disconnected_gets_no_draft(cx: &mut TestAppContext) {
    assert!(!offers_saved_server(cx, false));
}

/// Failure mode: the next person continues a draft of the previous one.
#[gpui_kit::test]
fn the_next_person_does_not_get_an_earlier_draft(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    let h = opened(cx, &backend);
    edit(cx, h, "release");
    click(cx, h, "definition-close");
    crate::remote_account::another_person(cx, h, &backend);
    click(cx, h, "resource:ApplicationSet:argocd:tenants:mock-dev");
    edit_button(cx, h);
    assert_eq!(yaml(cx, h), DEFINITION);
}
