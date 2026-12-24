//! What a namespace selection reads. Failure modes: two or more namespaces read
//! the whole cluster; one denied namespace hides the others or goes unnamed; a
//! read for an earlier selection finishes into a later one; a selection inside
//! rows that are already loaded reads them again.
use super::interaction::click;
use super::*;
use gpui_kit::{AnyWindowHandle, test::TestQueryExt};
use kubecove_gpui::backend::WatchTarget;

/// Answers reads for `a`, `b` and `c` with one Deployment each.
#[derive(Default)]
pub(super) struct NamespaceControls {
    enabled: AtomicBool,
    /// Whether a read of every namespace is denied, as for a user with Roles only.
    cluster_denied: AtomicBool,
    denied: Mutex<Option<&'static str>>,
    held: Mutex<Option<tokio::sync::oneshot::Receiver<()>>>,
    /// Holds every read while it is locked for writing.
    gate: Arc<tokio::sync::RwLock<()>>,
    scopes: Mutex<Vec<Vec<String>>>,
}

impl NamespaceControls {
    pub(super) fn read(&self, scope: &Scope) -> Option<Read<ScopeResult>> {
        if !self.enabled.load(Ordering::SeqCst) {
            return None;
        }
        self.scopes.lock().unwrap().push(scope.namespaces.clone());
        let every = ["a", "b", "c"];
        let mut result = ScopeResult::default();
        for name in every {
            result.namespaces.push(NamespaceSummary {
                name: name.into(),
                age: "1d".into(),
                created_at: None,
            });
        }
        if scope.namespaces.is_empty() && self.cluster_denied.load(Ordering::SeqCst) {
            result.warnings.push("Deployment: forbidden".into());
        } else {
            let denied = *self.denied.lock().unwrap();
            for name in every {
                if !scope.namespaces.is_empty() && !scope.namespaces.iter().any(|n| n == name) {
                    continue;
                }
                if denied == Some(name) {
                    let warning = format!("Deployment in {name}: forbidden");
                    result.warnings.push(warning);
                    continue;
                }
                result.resources.push(ResourceSummary::from(ResourceFields {
                    name: format!("web-{name}"),
                    namespace: Some(name.into()),
                    ..resource(&scope.context).into_fields()
                }));
            }
        }
        let held = self.held.lock().unwrap().take();
        let gate = self.gate.clone();
        Some(Box::pin(async move {
            if let Some(held) = held {
                let _ = held.await;
            }
            drop(gate.read().await);
            Ok(result)
        }))
    }

    /// The namespaces read since the last call. The lists of optional kinds
    /// follow in the scope of the read before them, so repeats count once.
    fn take_scopes(&self) -> Vec<Vec<String>> {
        let mut scopes = std::mem::take(&mut *self.scopes.lock().unwrap());
        scopes.dedup();
        scopes
    }
}

/// Opens Resources in a workspace saved with `namespaces`.
fn open_resources(
    cx: &mut TestAppContext,
    backend: &Arc<Controlled>,
    namespaces: &[&str],
) -> AnyWindowHandle {
    backend.namespaces.enabled.store(true, Ordering::SeqCst);
    backend.argo.document.lock().unwrap().workspaces =
        vec![kubecove_gpui::workspaces::SavedWorkspace {
            id: 1,
            name: "Parity mock workspace".into(),
            context: "mock-dev".into(),
            group: vec![],
            group_name: None,
            namespaces: namespaces.iter().map(|&name| name.into()).collect(),
            kinds: vec![],
            updated: 1,
            reviews: vec![],
        }];
    let handle = open(cx, backend.clone());
    click(cx, handle, "nav:Workloads");
    handle
}

fn rows(cx: &mut TestAppContext, handle: AnyWindowHandle) -> Vec<&'static str> {
    cx.run_until_parked();
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        [
            ("a", "resource:Deployment:a:web-a:mock-dev"),
            ("b", "resource:Deployment:b:web-b:mock-dev"),
            ("c", "resource:Deployment:c:web-c:mock-dev"),
        ]
        .into_iter()
        .filter(|(_, id)| window.try_find(*id).is_some())
        .map(|(name, _)| name)
        .collect()
    })
    .unwrap()
}

/// The namespace of each open Deployment watch, sorted.
fn watched(backend: &Controlled) -> Vec<Option<String>> {
    let streams = backend.live.streams.lock().unwrap();
    let mut namespaces: Vec<_> = streams
        .iter()
        .filter_map(|(target, sender)| match target {
            WatchTarget::Resource { key, .. }
                if key.resource_kind.kind == "Deployment" && !sender.is_closed() =>
            {
                Some(key.namespace.clone())
            }
            _ => None,
        })
        .collect();
    namespaces.sort();
    namespaces
}

fn some(names: &[&str]) -> Vec<Option<String>> {
    names.iter().map(|&name| Some(name.into())).collect()
}

#[gpui_kit::test]
fn a_workspace_with_two_namespaces_never_reads_the_cluster(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    *backend.namespaces.denied.lock().unwrap() = Some("b");
    let handle = open_resources(cx, &backend, &["b", "a"]);
    assert_eq!(rows(cx, handle), ["a"]);
    let scopes = backend.namespaces.take_scopes();
    assert!(!scopes.is_empty());
    assert!(scopes.iter().all(|read| read == &["a", "b"]), "{scopes:?}");
    assert_eq!(watched(&backend), some(&["a", "b"]));
    cx.update_window(handle, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("load-error").is_none());
        assert!(
            window
                .try_find_by_label("Deployment in b: forbidden")
                .is_some(),
            "the view names the namespace it could not read"
        );
    })
    .unwrap();
}

// The first click on a checked name under "All namespaces" unchecks it.
#[gpui_kit::test]
fn a_selection_inside_loaded_rows_reads_nothing(cx: &mut TestAppContext) {
    for limits in [&[][..], &["a", "b", "c"]] {
        let backend = Arc::new(Controlled::default());
        let handle = open_resources(cx, &backend, limits);
        assert_eq!(rows(cx, handle), ["a", "b", "c"]);
        backend.namespaces.take_scopes();
        let before = watched(&backend);
        click(cx, handle, "namespace-picker");
        click(cx, handle, "namespace-option:c");
        assert_eq!(rows(cx, handle), ["a", "b"]);
        assert_eq!(backend.namespaces.take_scopes(), Vec::<Vec<String>>::new());
        assert_eq!(watched(&backend), before);
    }
}

#[gpui_kit::test]
fn a_selection_reads_its_namespaces_when_the_cluster_is_denied(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    let denied = &backend.namespaces.cluster_denied;
    denied.store(true, Ordering::SeqCst);
    let handle = open_resources(cx, &backend, &[]);
    assert_eq!(rows(cx, handle), [""; 0]);
    backend.namespaces.take_scopes();
    click(cx, handle, "namespace-picker");
    click(cx, handle, "namespace-option:c");
    assert_eq!(rows(cx, handle), ["a", "b"]);
    assert_eq!(backend.namespaces.take_scopes(), [["a", "b"]]);
    assert_eq!(watched(&backend), some(&["a", "b"]));
}

#[gpui_kit::test]
fn switching_during_a_read_shows_only_the_last_selection(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    // A denied list leaves the loaded rows incomplete, so each selection reads.
    *backend.namespaces.denied.lock().unwrap() = Some("c");
    let handle = open_resources(cx, &backend, &["a", "b", "c"]);
    assert_eq!(rows(cx, handle), ["a", "b"]);
    backend.namespaces.take_scopes();
    let (release, held) = tokio::sync::oneshot::channel();
    *backend.namespaces.held.lock().unwrap() = Some(held);
    click(cx, handle, "namespace-picker");
    click(cx, handle, "namespace-option:c");
    click(cx, handle, "namespace-option:b");
    assert!(release.send(()).is_err(), "the replaced read is cancelled");
    assert_eq!(rows(cx, handle), ["a"]);
    assert_eq!(
        backend.namespaces.take_scopes(),
        [vec!["a".to_owned(), "b".into()], vec!["a".into()]]
    );
    assert_eq!(watched(&backend), some(&["a"]));
}

fn name_list(count: usize) -> Vec<String> {
    (0..count).map(|index| format!("ns-{index}")).collect()
}

// Failure mode: every kind and namespace reads its start version at once, so the
// lists double, pass the limit of 16 and hold back every row.
#[gpui_kit::test]
fn several_namespaces_read_no_start_versions(cx: &mut TestAppContext) {
    for (count, reads) in [(1, true), (20, false)] {
        let backend = super::live_data::start_versions_backend();
        let names = name_list(count);
        let names: Vec<_> = names.iter().map(String::as_str).collect();
        open_resources(cx, &backend, &names);
        assert_eq!(watched(&backend).len(), count);
        let log = backend.live.reads.lock().unwrap();
        assert_eq!(log.contains(&"version"), reads, "{count} namespaces");
    }
}

// Failure mode: each checked kind keeps to the limit by itself, so all kinds together pass it.
#[gpui_kit::test]
fn checked_kinds_read_at_most_16_lists_at_once(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    let names = name_list(20);
    let names: Vec<_> = names.iter().map(String::as_str).collect();
    let handle = open_resources(cx, &backend, &names);
    click(cx, handle, "kinds-picker");
    click(cx, handle, "pick-kind:Deployment");
    for (control, several) in [("pick-kind:Deployment", false), ("select-all-kinds", true)] {
        backend.views.kind_reads.lock().unwrap().clear();
        let held = backend.namespaces.gate.clone().try_write_owned().unwrap();
        click(cx, handle, control);
        assert_eq!(backend.views.kind_reads.lock().unwrap().len(), 16);
        drop(held);
        cx.run_until_parked();
        let reads = backend.views.kind_reads.lock().unwrap();
        let kinds: std::collections::HashSet<_> = reads.iter().map(|(_, kind)| kind).collect();
        assert_eq!(kinds.len() > 1, several, "{control}: {kinds:?}");
        assert!(reads.len() >= 20, "{control}: {}", reads.len());
    }
}

// Failure mode: the reads still cover only an Application's namespaces after its
// workspace closed, and the custom kind hides the others under "All namespaces".
#[gpui_kit::test]
fn a_custom_kind_after_an_application_covers_every_namespace(cx: &mut TestAppContext) {
    let backend = Arc::new(Controlled::default());
    let widget = json!({"group":"example.test","version":"v1","apiVersion":"example.test/v1","kind":"Widget","plural":"widgets","namespaced":true,"shortNames":[]});
    *backend.views.kinds.lock().unwrap() = vec![serde_json::from_value(widget).unwrap()];
    let app = json!({"cluster":"mock-dev","name":"shop","namespace":"argocd","age":"1d","project":"default","resourceNamespaces":["a","b"],"destinationNamespace":"a","kind":"Application","sources":[],"healthAssessment":kubecove_lib::models::HealthAssessment::default()});
    *backend.pages.inventory.lock().unwrap() = Some(kubecove_gpui::gitops::GitOpsInventory {
        argo: Some(vec![serde_json::from_value(app).unwrap()]),
        ..Default::default()
    });
    let handle = open_resources(cx, &backend, &[]);
    click(cx, handle, "nav:Custom Resources");
    super::interaction::advance_ms(cx, 1000);
    click(cx, handle, "custom-group:example.test");
    super::interaction::advance_ms(cx, 1000);
    // Straight from the Application's resources, and after leaving them for another page.
    for leave in [false, true] {
        click(cx, handle, "nav:GitOps");
        click(cx, handle, "gitops-resources:argoApp:mock-dev:argocd:shop");
        cx.run_until_parked();
        if leave {
            click(cx, handle, "nav:Workspace Overview");
        }
        click(cx, handle, "custom-kind:example.test/v1:Widget");
        cx.run_until_parked();
        let streams = backend.live.streams.lock().unwrap();
        let open: Vec<_> = streams
            .iter()
            .filter_map(|(target, sender)| match target {
                WatchTarget::Resource { key, .. }
                    if key.resource_kind.kind == "Widget" && !sender.is_closed() =>
                {
                    Some(key.namespace.clone())
                }
                _ => None,
            })
            .collect();
        assert_eq!(open, [None], "left through the Overview: {leave}");
    }
}

/// The requests of the real backend, counted and named by a fake API server.
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod requests {
    use super::super::scratch::Scratch;
    use kubecove_gpui::backend::{Backend, INSPECTION_KINDS, NativeBackend, Scope};
    use serde_json::{Value, json};
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    };
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    const NAMESPACES: usize = 100;
    const PER_NAMESPACE: usize = 50;
    /// The namespace whose lists the API server refuses.
    const DENIED: &str = "ns-007";

    #[derive(Default)]
    struct Log {
        lists: Mutex<Vec<String>>,
        rows: AtomicUsize,
    }

    fn items(namespace: Option<&str>, plural: &str) -> Vec<Value> {
        if !matches!(plural, "pods" | "configmaps") {
            return Vec::new();
        }
        let every: Vec<_> = (0..NAMESPACES)
            .map(|index| format!("ns-{index:03}"))
            .collect();
        (every.iter().map(String::as_str))
            .filter(|name| namespace.is_none_or(|wanted| wanted == *name))
            .flat_map(|name| {
                (0..PER_NAMESPACE).map(move |index| {
                    json!({"metadata":{"name":format!("{plural}-{index}"),"namespace":name,"uid":format!("{name}-{plural}-{index}")}})
                })
            })
            .collect()
    }

    /// The status and body for `target`, and the log of what it listed.
    fn answer(target: &str, log: &Log) -> (&'static str, Value) {
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        let number = |name: &str| {
            query
                .split('&')
                .find_map(|pair| pair.strip_prefix(name)?.strip_prefix('='))
                .and_then(|value| value.parse::<usize>().ok())
        };
        let parts: Vec<_> = path.trim_matches('/').split('/').collect();
        let plural = *parts.last().unwrap();
        let namespace = parts
            .iter()
            .position(|part| *part == "namespaces")
            .filter(|index| index + 2 < parts.len())
            .map(|index| parts[index + 1]);
        let start = number("continue").unwrap_or(0);
        if start == 0 {
            let scope = namespace.unwrap_or("*");
            log.lists.lock().unwrap().push(format!("{scope}/{plural}"));
        }
        if namespace == Some(DENIED) {
            let body = json!({"kind":"Status","apiVersion":"v1","status":"Failure","reason":"Forbidden","code":403,"message":format!("{plural} is forbidden")});
            return ("403 Forbidden", body);
        }
        let all = items(namespace, plural);
        let end = number("limit").map_or(all.len(), |limit| all.len().min(start + limit));
        log.rows.fetch_add(end - start, Ordering::SeqCst);
        let mut metadata = json!({"resourceVersion":"7"});
        if end < all.len() {
            metadata["continue"] = json!(end.to_string());
            metadata["remainingItemCount"] = json!(all.len() - end);
        }
        let body =
            json!({"kind":"List","apiVersion":"v1","metadata":metadata,"items":all[start..end]});
        ("200 OK", body)
    }

    async fn serve(listener: tokio::net::TcpListener, log: Arc<Log>) {
        loop {
            let (mut socket, _) = listener.accept().await.unwrap();
            let log = log.clone();
            tokio::spawn(async move {
                let mut head = Vec::new();
                let mut buffer = [0; 4096];
                while !head.windows(4).any(|part| part == b"\r\n\r\n") {
                    match socket.read(&mut buffer).await {
                        Ok(length) if length > 0 => head.extend_from_slice(&buffer[..length]),
                        _ => return,
                    }
                }
                let head = String::from_utf8(head).unwrap();
                let (status, body) = answer(head.split(' ').nth(1).unwrap(), &log);
                let body = body.to_string();
                let head = format!(
                    "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                    body.len()
                );
                let _ = socket.write_all((head + &body).as_bytes()).await;
            });
        }
    }

    #[test]
    fn each_selected_namespace_is_listed_once_per_kind() {
        if let Some(directory) = std::env::var_os("KUBECOVE_NAMESPACE_FIXTURE") {
            let runtime = tokio::runtime::Runtime::new().unwrap();
            runtime.block_on(count_requests(directory.into()));
            return;
        }
        let fixture = Scratch::new("namespace-reads-tests", "api");
        // KUBECONFIG belongs to the process, so a child reads the fake cluster.
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "namespace_reads::requests::each_selected_namespace_is_listed_once_per_kind",
                "--nocapture",
            ])
            .env("KUBECOVE_NAMESPACE_FIXTURE", &*fixture)
            .env("KUBECONFIG", fixture.join("config.json"))
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&output.stdout);
        println!("{text}");
        let errors = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{text}\n{errors}");
    }

    async fn count_requests(directory: std::path::PathBuf) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server = format!("http://{}", listener.local_addr().unwrap());
        let config = json!({"apiVersion":"v1","kind":"Config","current-context":"fixture",
            "clusters":[{"name":"fixture","cluster":{"server":server}}],
            "contexts":[{"name":"fixture","context":{"cluster":"fixture","user":"fixture"}}],
            "users":[{"name":"fixture","user":{}}]});
        std::fs::write(directory.join("config.json"), config.to_string()).unwrap();
        let log = Arc::new(Log::default());
        tokio::spawn(serve(listener, log.clone()));
        let names = |count: usize| -> Vec<String> {
            (10..10 + count)
                .map(|index| format!("ns-{index:03}"))
                .collect()
        };
        let mut denied = names(1);
        denied.push(DENIED.into());
        let cases = [
            ("every", vec![], 1),
            ("one", names(1), 1),
            ("two", names(2), 2),
            ("many", names(20), 20),
            ("denied", denied, 2),
        ];
        // The cached clients run on the runtime of the backend that made them.
        let mut backends = Vec::new();
        for (case, namespaces, lists) in cases {
            // A fresh store, so no case is served from another's lists.
            let backend = NativeBackend::with_settings_directory(directory.join(case)).unwrap();
            let scope = Scope {
                context: "fixture".into(),
                namespaces: namespaces.clone(),
            };
            let read = backend.scope_builtin_resources(scope, false).await.unwrap();
            backends.push(backend);
            let mut listed = std::mem::take(&mut *log.lists.lock().unwrap());
            let rows = log.rows.swap(0, Ordering::SeqCst);
            println!("{case}: {} lists, {rows} rows", listed.len());
            // The namespace names feed the picker and are read once whatever the selection.
            listed.retain(|list| list != "*/namespaces");
            assert_eq!(
                listed.len(),
                INSPECTION_KINDS.len() * lists,
                "{case}: {listed:?}"
            );
            for list in &listed {
                let (scope, _) = list.split_once('/').unwrap();
                assert!(
                    if namespaces.is_empty() {
                        scope == "*"
                    } else {
                        namespaces.iter().any(|name| name == scope)
                    },
                    "{case} listed {list}"
                );
            }
            let expected = if namespaces.is_empty() {
                NAMESPACES
            } else {
                namespaces.len()
            };
            let refused = usize::from(case == "denied");
            assert_eq!(
                read.resources.len(),
                (expected - refused) * PER_NAMESPACE * 2,
                "{case}"
            );
            assert_eq!(read.warnings.len(), refused * INSPECTION_KINDS.len());
            assert!(read.warnings.iter().all(|warning| warning.contains(DENIED)));
            assert_eq!(
                read.listed.len(),
                INSPECTION_KINDS.len() * (lists - refused)
            );
        }
    }
}
