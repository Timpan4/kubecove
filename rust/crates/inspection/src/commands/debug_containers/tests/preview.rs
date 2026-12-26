use super::*;
use DebugProfile::{Baseline, General, Restricted};

#[tokio::test]
async fn a_review_shows_the_exact_container_and_writes_nothing() {
    let cluster = Cluster::new();
    let preview = cluster.preview(request(General)).await.expect("preview");
    assert!(preview.container.starts_with("kubecove-debug-"));
    assert_eq!(preview.image, BUSYBOX);
    assert_eq!(preview.command, ["/bin/sh"]);
    assert_eq!(preview.target_container.as_deref(), Some("app"));
    assert_eq!(preview.process_namespace, "app");
    assert_eq!(preview.persistence, review::PERSISTENCE);
    assert_eq!(preview.admission_changes, Vec::<String>::new());
    assert!(
        preview.effect.ends_with("sees the processes of app."),
        "{}",
        preview.effect
    );
    assert!(
        preview
            .warnings
            .iter()
            .any(|warning| warning.starts_with("ReplicaSet web controls this Pod.")),
        "{:?}",
        preview.warnings
    );
    let (dry_runs, permissions) =
        cluster.server(|server| (server.dry_runs.clone(), server.permissions.clone()));
    assert_eq!(
        dry_runs,
        [json!({
            "metadata": { "uid": "uid-1", "resourceVersion": "41" },
            "spec": { "ephemeralContainers": [{
                "name": preview.container, "image": BUSYBOX, "command": ["/bin/sh"],
                "stdin": true, "tty": true, "targetContainerName": "app",
                "securityContext": { "capabilities": { "add": ["SYS_PTRACE"] } },
            }] },
        })]
    );
    for asked in &permissions {
        assert_eq!(asked["name"], "web-1");
        assert_eq!(asked["namespace"], "payments");
        assert_eq!(asked["resource"], "pods");
    }
    assert_eq!(cluster.writes(), 0);
}

fn lines(preview: &DebugContainerPreview) -> Vec<String> {
    preview
        .security
        .iter()
        .map(|setting| format!("{}: {}", setting.field, setting.value))
        .collect()
}

#[tokio::test]
async fn profiles_set_exactly_the_reviewed_security() {
    let cluster = Cluster::new();
    let preview = cluster.preview(request(Baseline)).await.expect("baseline");
    assert_eq!(lines(&preview), Vec::<String>::new());

    let restricted = [
        "allowPrivilegeEscalation: false",
        "capabilities.drop: ALL",
        "runAsNonRoot: true",
        "runAsUser: 65532",
        "seccompProfile.type: RuntimeDefault",
    ];
    // Root is never taken over from the target.
    for user in [Value::Null, json!(0)] {
        cluster.edit(|pod| {
            pod["spec"]["containers"][0]["securityContext"] = json!({ "runAsUser": user });
        });
        let preview = cluster
            .preview(request(Restricted))
            .await
            .expect("restricted");
        assert_eq!(lines(&preview), restricted);
    }
    cluster
        .edit(|pod| pod["spec"]["containers"][0]["securityContext"] = json!({ "runAsUser": 1000 }));
    let preview = cluster
        .preview(request(Restricted))
        .await
        .expect("restricted");
    assert!(lines(&preview).contains(&"runAsUser: 1000".to_string()));
}

#[tokio::test]
async fn a_pod_that_cannot_run_it_is_refused_before_a_dry_run() {
    type Edit = fn(&mut Value);
    let cases: [(Edit, &str); 6] = [
        (
            |pod| pod["metadata"]["annotations"] = json!({ "kubernetes.io/config.mirror": "hash" }),
            "is a mirror Pod",
        ),
        (
            |pod| pod["status"]["phase"] = json!("Succeeded"),
            "has finished",
        ),
        (
            |pod| pod["status"]["phase"] = json!("Failed"),
            "has finished",
        ),
        (
            |pod| pod["metadata"]["deletionTimestamp"] = json!("2026-12-24T10:00:00Z"),
            "is being deleted",
        ),
        (
            |pod| pod["spec"]["nodeName"] = Value::Null,
            "is not on a Node yet",
        ),
        (
            |pod| pod["spec"]["os"] = json!({ "name": "windows" }),
            "runs on Windows",
        ),
    ];
    for (edit, message) in cases {
        let cluster = Cluster::new();
        cluster.edit(edit);
        let error = cluster
            .preview(request(General))
            .await
            .expect_err("refused");
        assert_eq!(error.kind, AppErrorKind::Validation);
        assert!(error.message.contains(message), "{}", error.message);
        assert_eq!(cluster.server(|server| server.dry_runs.len()), 0);

        let state = cluster.state().await.expect("state");
        assert!(!state.available);
        assert!(state.blocked_reason.expect("reason").contains(message));
    }
}

#[tokio::test]
async fn a_replaced_or_deleted_pod_is_refused() {
    let cluster = Cluster::new();
    cluster.edit(|pod| pod["metadata"]["uid"] = json!("uid-2"));
    let error = cluster
        .preview(request(General))
        .await
        .expect_err("refused");
    assert!(error.message.contains("was replaced"), "{}", error.message);
    cluster.server(|server| server.pod = None);
    let error = cluster
        .preview(request(General))
        .await
        .expect_err("refused");
    assert_eq!(error.kind, AppErrorKind::NotFound);
}

#[tokio::test]
async fn every_permission_is_required() {
    for (pair, message) in [
        (
            "patch ephemeralcontainers",
            "Kubernetes denied patch pods/ephemeralcontainers.",
        ),
        ("create attach", "Kubernetes denied create pods/attach."),
        ("get attach", "Kubernetes denied get pods/attach."),
    ] {
        let cluster = Cluster::new();
        cluster.server(|server| server.denied.push(pair));
        let error = cluster.preview(request(General)).await.expect_err("denied");
        assert_eq!(error.kind, AppErrorKind::Forbidden);
        assert_eq!(error.message, message);
        assert_eq!(cluster.server(|server| server.dry_runs.len()), 0);
    }
}

#[tokio::test]
async fn an_admission_refusal_reads_as_one() {
    for code in [403, 422] {
        let cluster = Cluster::new();
        cluster.server(|server| server.refusal = Some((code, "violates PodSecurity")));
        let error = cluster
            .preview(request(General))
            .await
            .expect_err("refused");
        assert_eq!(error.kind, AppErrorKind::AdmissionDenied);
        assert_eq!(
            error.message,
            "Admission refused the debug container: violates PodSecurity"
        );
    }
}

#[tokio::test]
async fn admission_changes_are_named_without_their_values() {
    let cluster = Cluster::new();
    cluster.server(|server| {
        server.admission = json!({
            "image": "mirror.example.com/busybox:1.38.0",
            "env": [{ "name": "TOKEN", "value": "injected-secret" }],
            "imagePullPolicy": "IfNotPresent",
        });
    });
    let preview = cluster.preview(request(General)).await.expect("preview");
    assert_eq!(preview.image, "mirror.example.com/busybox:1.38.0");
    assert_eq!(preview.admission_changes, ["env", "image"]);
    let sent = serde_json::to_string(&preview).expect("JSON");
    assert!(!sent.contains("injected-secret"), "{sent}");
}

#[tokio::test]
async fn admission_may_not_change_what_runs() {
    for admission in [
        json!({ "command": ["/bin/other"] }),
        json!({ "args": ["-c", "id"] }),
        json!({ "targetContainerName": "proxy" }),
        json!({ "name": "other" }),
    ] {
        let cluster = Cluster::new();
        cluster.server(|server| server.admission = admission);
        let error = cluster
            .preview(request(General))
            .await
            .expect_err("refused");
        assert_eq!(error.kind, AppErrorKind::AdmissionDenied);
    }
}

#[tokio::test]
async fn input_that_rust_does_not_know_is_refused() {
    let cluster = Cluster::new();
    let unknown = DebugContainerRequest {
        target_container: Some("missing".into()),
        ..request(General)
    };
    let error = cluster.preview(unknown).await.expect_err("refused");
    assert!(
        error.message.contains("no container missing"),
        "{}",
        error.message
    );
    let credentials = DebugContainerRequest {
        image: "user:secret@registry.example.com/a".into(),
        ..request(General)
    };
    let error = cluster.preview(credentials).await.expect_err("refused");
    assert!(!error.message.contains("secret"), "{}", error.message);
    assert_eq!(cluster.server(|server| server.dry_runs.len()), 0);
}

#[tokio::test]
async fn warnings_name_what_can_go_wrong() {
    let cluster = Cluster::new();
    cluster.edit(|pod| pod["spec"]["securityContext"] = json!({ "runAsNonRoot": true }));
    let preview = cluster
        .preview(DebugContainerRequest {
            image: "registry.example.com/debug".into(),
            target_container: Some("proxy".into()),
            ..request(General)
        })
        .await
        .expect("preview");
    for expected in [
        "including mounted Secrets",
        "proxy is not running",
        "does not allow root",
        "not on KubeCove's list",
        "no fixed version",
    ] {
        assert!(
            preview
                .warnings
                .iter()
                .any(|warning| warning.contains(expected)),
            "{expected}: {:?}",
            preview.warnings
        );
    }
}

// Failure mode: a review promises an isolated shell in a Pod that shares the Node's namespaces.
#[tokio::test]
async fn a_pod_in_the_process_namespace_of_its_node_is_reviewed_as_one() {
    let cluster = Cluster::new();
    cluster.edit(|pod| pod["spec"]["hostPID"] = json!(true));
    let state = cluster.state().await.expect("state");
    assert!(state.available && state.host_processes);
    // The kubelet ignores the target container here.
    for target_container in [None, Some("app".to_string())] {
        let preview = cluster
            .preview(DebugContainerRequest {
                target_container,
                ..request(General)
            })
            .await
            .expect("preview");
        assert_eq!(preview.process_namespace, "Node");
        assert!(
            preview
                .effect
                .ends_with("shares the Pod's network and sees every process on the Node."),
            "{}",
            preview.effect
        );
        let first = &preview.warnings[0];
        assert!(first.contains("hostPID"), "{first}");
        assert!(first.contains("the Node's files"), "{first}");
        let all = preview.warnings.join(" ");
        assert!(!all.contains("hostNetwork"), "{all}");
        assert!(!all.contains("files of app"), "{all}");
    }
}

#[tokio::test]
async fn a_pod_in_the_network_of_its_node_is_reviewed_as_one() {
    let cluster = Cluster::new();
    cluster.edit(|pod| {
        pod["spec"]["hostNetwork"] = json!(true);
        pod["spec"]["hostIPC"] = json!(true);
    });
    assert!(!cluster.state().await.expect("state").host_processes);
    let preview = cluster
        .preview(DebugContainerRequest {
            target_container: None,
            ..request(General)
        })
        .await
        .expect("preview");
    assert_eq!(preview.process_namespace, "Not shared");
    assert!(
        preview
            .effect
            .ends_with("uses the network of the Node and sees only its own processes."),
        "{}",
        preview.effect
    );
    assert!(
        preview.warnings[0].contains("hostNetwork"),
        "{:?}",
        preview.warnings
    );
    assert!(
        preview.warnings[1].contains("hostIPC"),
        "{:?}",
        preview.warnings
    );
}

#[tokio::test]
async fn containers_that_share_their_processes_are_named_together() {
    let cluster = Cluster::new();
    cluster.edit(|pod| pod["spec"]["shareProcessNamespace"] = json!(true));
    let preview = cluster.preview(request(General)).await.expect("preview");
    assert_eq!(preview.process_namespace, "Every container in the Pod");
}
