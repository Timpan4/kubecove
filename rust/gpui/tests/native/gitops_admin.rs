//! Failure modes: a credential change that is previewed without a Secret or with the wrong one, a
//! form or a refusal that outlives its context, a toggle that shows nothing, and administration that stays after access was taken away.
use crate::argo::{scroll, step};
use crate::*;
use gpui_kit::AnyWindowHandle;
use kubecove_lib::models::{
    ArgoAdminInventory, FluxAdminInventory, GitOpsAdminChange, GitOpsAdminRequest,
    GitOpsAdminTarget, GitOpsCredentialReference, GitOpsSharedFailures, PlanPreview,
};

const REASON: &str =
    "Administration needs list secrets in argocd. Access to Applications does not include it.";

#[derive(Default)]
pub(crate) struct AdminControls {
    enabled: AtomicBool,
    denied: AtomicBool,
    failing: AtomicBool,
    previews: Mutex<Vec<GitOpsAdminRequest>>,
}

fn answer<T: serde::de::DeserializeOwned + Send + 'static>(value: serde_json::Value) -> Read<T> {
    Box::pin(async move { Ok(serde_json::from_value(value).unwrap()) })
}

impl AdminControls {
    /// The registration, the Secret that replaces its credential, and one of another namespace.
    pub(crate) fn rows(&self, context: &str) -> Option<Vec<ResourceSummary>> {
        self.enabled.load(Ordering::SeqCst).then(|| {
            [
                ("argocd", "repo-fixtures"),
                ("argocd", "team-token"),
                ("payments", "other-token"),
            ]
            .map(|(namespace, name)| {
                serde_json::from_value(json!({
                    "kind": "Secret", "apiVersion": "v1", "cluster": context, "name": name,
                    "namespace": namespace, "age": "1d", "uid": format!("uid-{name}"),
                }))
                .unwrap()
            })
            .into()
        })
    }

    pub(crate) fn failures(&self, context: &str) -> Read<GitOpsSharedFailures> {
        let groups = if self.failing.load(Ordering::SeqCst) {
            json!([{
                "id": "hidden-users", "message": "authentication required", "affected": [],
                "cause": { "provider": "argo", "kind": "repository", "label": "git.example.test" },
                "hidden": { "message": "More objects may be affected." },
            }])
        } else {
            json!([])
        };
        answer(json!({
            "cluster": context, "readAt": "2026-06-29T09:12:00Z", "groups": groups, "independent": [],
            "complete": true, "readGaps": [],
        }))
    }

    pub(crate) fn argo(&self, context: &str) -> Read<ArgoAdminInventory> {
        let denied = self.denied.load(Ordering::SeqCst);
        let mut access = json!({
            "allowed": !denied, "requiredPermission": "list secrets in argocd",
        });
        let mut repositories = json!([]);
        if denied {
            access["reason"] = json!(REASON);
        } else {
            repositories = json!([{
                "object": {
                    "cluster": context, "apiVersion": "v1", "kind": "Secret",
                    "namespace": "argocd", "name": "repo-fixtures", "uid": "uid-repo-fixtures",
                },
                "role": "repository", "name": "fixtures", "url": "https://git.example.test/a.git",
                "repositoryType": "git", "dependents": { "objects": [] },
                "connection": { "state": "working", "detail": "" },
            }]);
        }
        answer(json!({
            "cluster": context, "readAt": "2026-06-29T09:12:00Z", "state": "ready", "readGaps": [],
            "instances": [{
                "namespace": "argocd", "access": access, "repositories": repositories,
                "destinations": [], "projects": [],
            }],
        }))
    }

    pub(crate) fn flux(&self, context: &str) -> Read<FluxAdminInventory> {
        answer(json!({
            "cluster": context, "readAt": "2026-06-29T09:12:00Z", "state": "notInstalled",
            "access": { "allowed": true, "requiredPermission": "list deployments.apps" },
            "controllers": [], "missingKinds": [], "unknownKinds": [], "latency": [],
            "sourceFailures": [], "tenants": [], "crossNamespace": [], "impersonation": [],
            "readGaps": [],
        }))
    }

    pub(crate) fn preview(&self, request: GitOpsAdminRequest) -> Read<PlanPreview> {
        let context = request.cluster_context.clone();
        self.previews.lock().unwrap().push(request);
        answer(json!({
            "blockedReason": "Not confirmable in this test.", "kind": "gitOpsAdministration",
            "clusterContext": context, "inputDigest": "digest", "onFailure": "stop",
            "items": [], "notices": [],
        }))
    }
}

macro_rules! controlled {
    () => {
        fn gitops_shared_failures(
            &self,
            context: String,
            _: Vec<String>,
        ) -> Read<kubecove_lib::models::GitOpsSharedFailures> {
            self.gitops_admin.failures(&context)
        }
        fn argo_admin_inventory(
            &self,
            context: String,
            _: Vec<String>,
        ) -> Read<kubecove_lib::models::ArgoAdminInventory> {
            self.gitops_admin.argo(&context)
        }
        fn flux_admin_inventory(
            &self,
            context: String,
            _: Vec<String>,
        ) -> Read<kubecove_lib::models::FluxAdminInventory> {
            self.gitops_admin.flux(&context)
        }
        fn preview_gitops_administration(
            &self,
            request: kubecove_lib::models::GitOpsAdminRequest,
        ) -> Read<kubecove_lib::models::PlanPreview> {
            self.gitops_admin.preview(request)
        }
    };
}
pub(crate) use controlled;

fn click(cx: &mut TestAppContext, handle: AnyWindowHandle, id: &str) {
    step(cx, handle, |window, cx| {
        scroll::reveal(window, "page", id, cx);
        window.click(id.to_owned(), cx);
    });
}

fn open_administration(cx: &mut TestAppContext, backend: &Arc<Controlled>) -> AnyWindowHandle {
    backend.gitops_admin.enabled.store(true, Ordering::SeqCst);
    let handle = open(cx, backend.clone());
    step(cx, handle, |window, cx| {
        if window.try_find("nav:Administration").is_none() {
            window.click("nav-toggle:GitOps", cx);
        }
    });
    // The branch unfolds over a few frames.
    cx.background_executor
        .advance_clock(std::time::Duration::from_secs(1));
    step(cx, handle, |window, cx| {
        scroll::reveal(window, "sidebar-tree", "nav:Administration", cx);
        window.click("nav:Administration", cx);
    });
    handle
}

const ROTATE: &str = "gitops-admin-edit:argocd:Repositories:uid-repo-fixtures";

#[gpui_kit::test]
fn a_rotation_is_reviewed_only_with_a_chosen_secret_and_sends_its_name_and_uid(
    cx: &mut TestAppContext,
) {
    let backend = Arc::new(Controlled::default());
    let handle = open_administration(cx, &backend);
    click(cx, handle, ROTATE);
    click(cx, handle, "gitops-admin-form-review");
    step(cx, handle, |window, _| {
        assert_eq!(
            window.find("gitops-admin-form-error").label(),
            Some("Choose the Secret that holds the credential.")
        );
    });
    assert!(backend.gitops_admin.previews.lock().unwrap().is_empty());

    // The registration itself and Secrets of other namespaces are not offered, so the first
    // choice is the only one.
    step(cx, handle, |window, cx| {
        window.within("gitops-admin-secret").click("input", cx);
        window.press("down", cx);
        window.press("enter", cx);
    });
    click(cx, handle, "gitops-admin-form-review");
    let expected = GitOpsAdminRequest {
        cluster_context: "mock-dev".into(),
        namespace: "argocd".into(),
        change: GitOpsAdminChange::RotateRepositoryCredential {
            target: GitOpsAdminTarget {
                name: "repo-fixtures".into(),
                uid: "uid-repo-fixtures".into(),
            },
            credential: GitOpsCredentialReference::Secret {
                name: "team-token".into(),
                uid: "uid-team-token".into(),
            },
        },
        kubeconfig_env_var: None,
    };
    assert_eq!(*backend.gitops_admin.previews.lock().unwrap(), [expected]);
    step(cx, handle, |window, _| {
        assert!(window.find("plan-dialog").visible());
    });
}

#[gpui_kit::test]
fn enter_in_a_field_reviews_the_change(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    let handle = open_administration(cx, &backend);
    click(cx, handle, "gitops-admin-create:argocd:Create project");
    // The first field has the focus.
    step(cx, handle, |window, cx| {
        window.input("team", cx);
        window.press("enter", cx);
    });
    let previews = backend.gitops_admin.previews.lock().unwrap();
    assert!(
        matches!(
            previews.as_slice(),
            [GitOpsAdminRequest { change: GitOpsAdminChange::CreateProject { name, .. }, .. }]
                if name == "team"
        ),
        "{previews:?}"
    );
}

fn has_error(cx: &mut TestAppContext, handle: AnyWindowHandle, expected: bool) {
    step(cx, handle, |window, _| {
        let error = window.try_find("gitops-admin-form-error");
        assert_eq!(error.is_some(), expected);
    });
}

#[gpui_kit::test]
fn a_refusal_goes_away_when_the_form_changes(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    let handle = open_administration(cx, &backend);
    let review = |cx: &mut TestAppContext| {
        click(cx, handle, "gitops-admin-form-review");
        has_error(cx, handle, true);
    };

    click(cx, handle, "gitops-admin-create:argocd:Register repository");
    review(cx);
    click(cx, handle, "gitops-admin-name");
    has_error(cx, handle, true);
    step(cx, handle, |window, cx| window.input("a", cx));
    has_error(cx, handle, false);
    review(cx);
    click(cx, handle, "gitops-admin-type:Helm");
    has_error(cx, handle, false);
    click(cx, handle, "gitops-admin-form-cancel");

    click(cx, handle, ROTATE);
    review(cx);
    step(cx, handle, |window, cx| {
        window.within("gitops-admin-secret").click("input", cx);
        window.press("down", cx);
        window.press("enter", cx);
    });
    has_error(cx, handle, false);
    click(cx, handle, "gitops-admin-form-cancel");

    click(cx, handle, "gitops-admin-create:argocd:Create project");
    review(cx);
    click(cx, handle, "gitops-admin-destinations");
    step(cx, handle, |window, cx| window.input("edge", cx));
    has_error(cx, handle, false);
}

#[gpui_kit::test]
fn a_cause_without_a_readable_object_has_no_toggle(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    backend.gitops_admin.failing.store(true, Ordering::SeqCst);
    let handle = open_administration(cx, &backend);
    step(cx, handle, |window, _| {
        let label = |part: &str| {
            let element = window.find(format!("gitops-admin-{part}:Argo CD:hidden-users"));
            element.label().map(str::to_owned)
        };
        assert_eq!(label("affected").as_deref(), Some("0 affected"));
        assert_eq!(
            label("hidden").as_deref(),
            Some("More objects may be affected.")
        );
        assert!(
            window
                .try_find("gitops-admin-toggle:Argo CD:hidden-users")
                .is_none()
        );
    });
}

#[gpui_kit::test]
fn cancel_returns_the_focus_to_the_button_that_opened_the_form(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    let handle = open_administration(cx, &backend);
    click(cx, handle, ROTATE);
    click(cx, handle, "gitops-admin-form-cancel");
    step(cx, handle, |window, cx| {
        assert!(window.try_find("gitops-admin-form").is_none());
        let focused = kubecove_gpui::focused_control(window, cx).map(|id| id.to_string());
        assert_eq!(focused.as_deref(), Some(ROTATE));
    });
}

#[gpui_kit::test]
fn another_context_drops_the_open_form(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    let handle = open_administration(cx, &backend);
    click(cx, handle, ROTATE);
    step(cx, handle, |window, cx| {
        assert!(window.try_find("gitops-admin-form").is_some());
        window.within("context").click("input", cx);
        window.press("down", cx);
        window.press("enter", cx);
    });
    step(cx, handle, |window, _| {
        assert_eq!(window.find("scope-context").label(), Some("mock-other"));
        assert!(window.try_find("gitops-admin-form").is_none());
    });
}

#[gpui_kit::test]
fn lost_access_leaves_only_the_reason(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    let handle = open_administration(cx, &backend);
    click(cx, handle, ROTATE);
    backend.gitops_admin.denied.store(true, Ordering::SeqCst);
    click(cx, handle, "gitops-admin-refresh");
    step(cx, handle, |window, _| {
        assert_eq!(
            window.find("gitops-admin-denied:Argo CD:argocd").label(),
            Some(REASON)
        );
        assert!(window.try_find("gitops-admin-form").is_none());
        let panel = window.within("gitops-admin-panel:Argo CD");
        assert!(panel.find_all_by_role(gpui_kit::Role::Button).is_empty());
    });
}
