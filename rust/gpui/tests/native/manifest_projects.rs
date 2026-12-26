//! Failure modes of a local manifest project that the shared scenarios cannot see:
//! - a Plan of files that changed on disk after their preview, or that cannot be read again;
//! - an edit that was never previewed reaches a Plan or a comparison, or is lost on close;
//! - a Plan of a preview that misses objects;
//! - a cluster read that goes on, or an answer that shows, after the page closed;
//! - one of several owners chosen for the user;
//! - a local Secret value on the screen before the user asked for it.
use super::super::argo::{scroll, step};
use super::super::*;
use gpui_kit::test::TestQueryExt;
use gpui_kit::{AnyWindowHandle, Window};
use kubecove_gpui::backend::{ManifestSource, PickedManifests};
use kubecove_lib::models::{
    ManifestLiveComparison, ManifestLiveComparisonRequest, ManifestOwnerRequest, ManifestOwnership,
    ManifestProjectFiles, ManifestProjectInspection, ManifestProjectRequest, PlanInputFile,
};
use tokio::sync::oneshot;

const SERVICE: &str = "apiVersion: v1\nkind: Service\nmetadata:\n  name: api\n";
const SECRET: &str =
    "apiVersion: v1\nkind: Secret\nmetadata:\n  name: api\nstringData:\n  token: s3cret\n";
const LIVE: &str = "manifest-live:v1:Service::api";

#[derive(Default)]
pub(in super::super) struct ManifestControls {
    /// What a read finds on disk.
    disk: Mutex<Vec<PlanInputFile>>,
    /// The error of the next read.
    failure: Mutex<Option<AppError>>,
    incomplete: AtomicBool,
    inspected: Mutex<Vec<ManifestProjectRequest>>,
    compared: Mutex<Vec<ManifestLiveComparisonRequest>>,
    /// Holds the answer of the next cluster comparison.
    gate: Mutex<Option<oneshot::Receiver<()>>>,
    /// Lists one Deployment that has two owners.
    owned: AtomicBool,
    owners: Mutex<Vec<ManifestOwnerRequest>>,
}

impl ManifestControls {
    pub(in super::super) fn rows(&self, context: &str) -> Option<Vec<ResourceSummary>> {
        self.owned.load(Ordering::SeqCst).then(|| {
            let mut row = resource(context);
            row.uid = Some("uid-api".into());
            vec![row]
        })
    }

    pub(in super::super) fn read(&self) -> Read<ManifestProjectFiles> {
        let failure = self.failure.lock().unwrap().take();
        let files = self.disk.lock().unwrap().clone();
        Box::pin(async move {
            match failure {
                Some(failure) => Err(failure),
                None => Ok(ManifestProjectFiles {
                    label: "shop".into(),
                    files,
                    skipped: Vec::new(),
                }),
            }
        })
    }

    pub(in super::super) fn pick(&self) -> Read<Option<PickedManifests>> {
        let read = self.read();
        Box::pin(async move {
            let files = read.await?;
            let source = ManifestSource::new(Vec::new());
            Ok(Some(PickedManifests { source, files }))
        })
    }

    pub(in super::super) fn inspect(
        &self,
        request: ManifestProjectRequest,
    ) -> Read<ManifestProjectInspection> {
        let complete = !self.incomplete.load(Ordering::SeqCst);
        let files: Vec<_> = request
            .files
            .iter()
            .map(|file| json!({ "path": file.path, "role": "manifest", "bytes": 1, "usedBy": [] }))
            .collect();
        let entry = json!({ "kind": "manifests", "path": "" });
        let inspection = json!({
            "inputDigest": "digest", "selected": entry, "files": files,
            "entries": [{
                "kind": "manifests", "path": "", "label": "Manifests",
                "usedByEntry": false, "fileCount": files.len(),
            }],
            "references": [], "diagnostics": [],
            "objects": [{
                "object": { "apiVersion": "v1", "kind": "Service", "name": "api" },
                "origin": { "path": "service.yaml", "line": 1 },
                "yaml": SERVICE, "redacted": false,
            }],
            "complete": complete, "schemas": { "state": "notRequested" },
        });
        self.inspected.lock().unwrap().push(request);
        Box::pin(async move { Ok(serde_json::from_value(inspection).unwrap()) })
    }

    pub(in super::super) fn compare(
        &self,
        request: ManifestLiveComparisonRequest,
    ) -> Read<ManifestLiveComparison> {
        let part = json!({ "state": "available", "yaml": SERVICE });
        let result = json!({
            "clusterContext": request.cluster_context, "object": request.object,
            "origin": { "path": "service.yaml", "line": 1 },
            "local": part, "admission": part, "live": part, "fields": [],
        });
        self.compared.lock().unwrap().push(request);
        let gate = self.gate.lock().unwrap().take();
        Box::pin(async move {
            if let Some(gate) = gate {
                let _ = gate.await;
            }
            Ok(serde_json::from_value(result).unwrap())
        })
    }

    pub(in super::super) fn owner(&self, request: ManifestOwnerRequest) -> Read<ManifestOwnership> {
        let candidate = |kind: &str, api: &str, object: &str| {
            json!({
                "kind": kind,
                "controller": {
                    "apiVersion": api, "kind": object, "namespace": "gitops", "name": "shop",
                },
                "evidence": [{ "basis": "liveMetadata", "detail": "A label names it." }],
            })
        };
        let ownership = json!({
            "object": request.object, "decision": "ambiguous",
            "candidates": [
                candidate("argoSource", "argoproj.io/v1alpha1", "Application"),
                candidate("fluxSource", "helm.toolkit.fluxcd.io/v2", "HelmRelease"),
            ],
            "routes": [
                { "kind": "localDraft", "available": false, "reason": "No project is open." },
                { "kind": "owningSource", "available": false, "reason": "Several sources claim this object." },
                { "kind": "liveChange", "available": true, "reason": "Application shop can overwrite a direct change." },
            ],
            "gaps": [],
        });
        self.owners.lock().unwrap().push(request);
        Box::pin(async move { Ok(serde_json::from_value(ownership).unwrap()) })
    }

    fn write(&self, path: &str, content: &str) {
        let mut disk = self.disk.lock().unwrap();
        disk.retain(|file| file.path != path);
        disk.push(PlanInputFile {
            path: path.into(),
            content: content.into(),
        });
    }

    /// The service file of the last preview.
    fn previewed(&self) -> String {
        let inspected = self.inspected.lock().unwrap();
        let mut files = inspected.last().unwrap().files.iter();
        let service = files.find(|file| file.path == "service.yaml").unwrap();
        service.content.clone()
    }
}

/// The `Backend` methods of `Controlled` that these controls answer.
macro_rules! controlled {
    () => {
        fn pick_manifest_project(
            &self,
            _pick: kubecove_gpui::backend::ManifestPick,
        ) -> Read<Option<kubecove_gpui::backend::PickedManifests>> {
            self.manifest_projects.pick()
        }
        fn read_manifest_source(
            &self,
            _source: kubecove_gpui::backend::ManifestSource,
        ) -> Read<kubecove_lib::models::ManifestProjectFiles> {
            self.manifest_projects.read()
        }
        fn inspect_manifest_project(
            &self,
            request: kubecove_lib::models::ManifestProjectRequest,
        ) -> Read<kubecove_lib::models::ManifestProjectInspection> {
            self.manifest_projects.inspect(request)
        }
        fn compare_manifest_with_live(
            &self,
            request: kubecove_lib::models::ManifestLiveComparisonRequest,
        ) -> Read<kubecove_lib::models::ManifestLiveComparison> {
            self.manifest_projects.compare(request)
        }
        fn resolve_manifest_owner(
            &self,
            request: kubecove_lib::models::ManifestOwnerRequest,
        ) -> Read<kubecove_lib::models::ManifestOwnership> {
            self.manifest_projects.owner(request)
        }
    };
}
pub(crate) use controlled;

fn click(cx: &mut TestAppContext, h: AnyWindowHandle, id: &'static str) {
    step(cx, h, |w, cx| {
        scroll::reveal(w, "page", id, cx);
        w.click(id, cx);
    });
}

fn go(cx: &mut TestAppContext, h: AnyWindowHandle, row: &'static str) {
    step(cx, h, |w, cx| {
        scroll::reveal(w, "sidebar-tree", row, cx);
        w.click(row, cx);
    });
}

/// Opens a project with a Service and a Secret.
fn opened(cx: &mut TestAppContext) -> (Arc<Controlled>, AnyWindowHandle) {
    let backend = Arc::new(Controlled::default());
    backend.manifest_projects.write("service.yaml", SERVICE);
    backend.manifest_projects.write("secret.yaml", SECRET);
    let h = open(cx, backend.clone());
    go(cx, h, "nav:Manifests");
    click(cx, h, "manifests-open-folder");
    (backend, h)
}

fn type_in_service(cx: &mut TestAppContext, h: AnyWindowHandle, text: &'static str) {
    click(cx, h, "manifest-file:service.yaml");
    click(cx, h, "manifest-editor");
    step(cx, h, |w, cx| {
        w.press("secondary-a", cx);
        w.input(text, cx);
    });
}

fn shows(window: &Window, id: &'static str) -> bool {
    window.try_find(id).is_some()
}

#[gpui_kit::test]
fn files_that_changed_on_disk_are_previewed_before_a_review(cx: &mut TestAppContext) {
    let (backend, h) = opened(cx);
    let changed = "apiVersion: v1\nkind: Service\nmetadata:\n  name: other\n";
    backend.manifest_projects.write("service.yaml", changed);
    click(cx, h, "manifest-review");
    step(cx, h, |w, _| {
        assert!(!shows(w, "plan-dialog"));
        let notice = w.find("manifest-files-changed");
        assert!(notice.label().unwrap().contains("service.yaml"));
    });
    assert_eq!(backend.manifest_projects.previewed(), changed);

    click(cx, h, "manifest-review");
    step(cx, h, |w, _| assert!(shows(w, "plan-dialog")));
}

#[gpui_kit::test]
fn files_that_cannot_be_read_again_are_not_reviewed(cx: &mut TestAppContext) {
    let (backend, h) = opened(cx);
    let gone = AppError::new("service.yaml could not be read", AppErrorKind::Io);
    *backend.manifest_projects.failure.lock().unwrap() = Some(gone);
    click(cx, h, "manifest-review");
    step(cx, h, |w, _| {
        assert!(!shows(w, "plan-dialog"));
        assert!(shows(w, "manifest-files-failed"));
    });
}

#[gpui_kit::test]
fn an_edit_is_previewed_before_use_and_kept_on_close(cx: &mut TestAppContext) {
    let (backend, h) = opened(cx);
    type_in_service(cx, h, "kind: Edited");
    step(cx, h, |w, _| {
        for id in ["manifest-review", "manifest-schemas", LIVE] {
            assert_eq!(w.find(id).disabled(), Some(true), "{id}");
        }
    });
    assert_eq!(backend.manifest_projects.previewed(), SERVICE);

    click(cx, h, "manifests-close");
    step(cx, h, |w, _| assert!(shows(w, "manifest-closing")));
    click(cx, h, "manifest-keep");
    click(cx, h, "manifest-draft-preview");
    assert_eq!(backend.manifest_projects.previewed(), "kind: Edited");

    // The edit is not on disk, so reading the files again must not lose it.
    click(cx, h, "manifests-reload");
    step(cx, h, |w, _| {
        assert!(shows(w, "manifest-files-unchanged"));
        let editor = w.find_by_label("Source of service.yaml");
        assert_eq!(editor.value(), Some("kind: Edited"));
        assert_eq!(w.find("manifest-review").disabled(), None);
    });
}

#[gpui_kit::test]
fn a_preview_that_misses_objects_has_no_plan(cx: &mut TestAppContext) {
    let (backend, h) = opened(cx);
    backend
        .manifest_projects
        .incomplete
        .store(true, Ordering::SeqCst);
    backend.manifest_projects.write("service.yaml", "a: [");
    click(cx, h, "manifests-reload");
    step(cx, h, |w, _| {
        assert!(shows(w, "manifest-incomplete"));
        assert_eq!(w.find("manifest-review").disabled(), Some(true));
    });
}

#[gpui_kit::test]
fn leaving_the_page_ends_its_cluster_read(cx: &mut TestAppContext) {
    let (backend, h) = opened(cx);
    let (send, gate) = oneshot::channel();
    *backend.manifest_projects.gate.lock().unwrap() = Some(gate);
    click(cx, h, LIVE);
    {
        let compared = backend.manifest_projects.compared.lock().unwrap();
        assert_eq!(compared.len(), 1);
        assert_eq!(compared[0].cluster_context, "mock-dev");
    }
    assert!(!send.is_closed());
    go(cx, h, "nav:Helm");
    assert!(send.is_closed(), "the comparison still runs");

    go(cx, h, "nav:Manifests");
    step(cx, h, |w, _| {
        assert!(shows(w, "manifest-project"), "the project was lost");
        assert!(!shows(w, "manifest-cluster"));
    });
}

#[gpui_kit::test]
fn a_local_secret_value_shows_only_on_request(cx: &mut TestAppContext) {
    let (_, h) = opened(cx);
    click(cx, h, "manifest-file:secret.yaml");
    step(cx, h, |w, _| {
        assert!(shows(w, "manifest-source-lines"));
        for element in w.elements() {
            let texts = [element.label(), element.description(), element.value()];
            let leak = texts
                .into_iter()
                .flatten()
                .any(|text| text.contains("s3cret"));
            assert!(!leak, "{:?} shows the value", element.path());
        }
    });
    click(cx, h, "manifest-source-reveal");
    step(cx, h, |w, _| {
        let editor = w.find_by_label("Source of secret.yaml");
        assert_eq!(editor.value(), Some(SECRET));
    });
}

#[gpui_kit::test]
fn competing_owners_leave_the_choice_to_the_user(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    backend
        .manifest_projects
        .owned
        .store(true, Ordering::SeqCst);
    let h = open(cx, backend.clone());
    step(cx, h, |w, cx| {
        w.click("resource:Deployment:payments:payments-api:mock-dev", cx)
    });
    // The lookup reads the cluster, so opening the object must not start it.
    assert!(backend.manifest_projects.owners.lock().unwrap().is_empty());
    step(cx, h, |w, cx| {
        scroll::reveal(w, "detail-body", "manifest-owner-find", cx);
        w.click("manifest-owner-find", cx);
    });
    step(cx, h, |w, _| {
        assert!(shows(w, "manifest-owner:ambiguous"));
        assert!(shows(w, "manifest-owner-candidate:0"));
        assert!(shows(w, "manifest-owner-candidate:1"));
        assert_eq!(w.find("manifest-route:owningSource").disabled(), Some(true));
        assert_eq!(w.find("manifest-route:liveChange").disabled(), None);
    });
    let owners = backend.manifest_projects.owners.lock().unwrap();
    assert_eq!(owners.len(), 1);
    assert_eq!(owners[0].object.uid, "uid-api");
}

/// Failure mode: the next person sees the files that the previous one opened.
#[gpui_kit::test]
fn the_next_person_does_not_see_an_earlier_project(cx: &mut TestAppContext) {
    let (backend, h) = opened(cx);
    step(cx, h, |w, _| assert!(shows(w, "manifest-project")));
    crate::remote_account::another_person(cx, h, &backend);
    go(cx, h, "nav:Manifests");
    step(cx, h, |w, _| {
        assert!(shows(w, "manifests-open-folder"));
        assert!(!shows(w, "manifest-project"));
    });
}
