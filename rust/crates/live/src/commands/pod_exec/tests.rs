use super::*;
use crate::commands::LiveSessionScope;
use crate::models::{LiveSessionCleanupRequest, PodExecSessionStatus};

fn valid_request() -> PodExecSessionRequest {
    PodExecSessionRequest {
        cluster_context: "kind-dev".to_string(),
        kubeconfig_env_var: None,
        namespace: "default".to_string(),
        pod_name: "api-0".to_string(),
        pod_uid: None,
        container: Some("api".to_string()),
        command: vec!["/bin/sh".to_string()],
        stdin: true,
        tty: true,
        terminal_size: PodExecTerminalSize {
            cols: 100,
            rows: 32,
        },
        confirmation: crate::models::PodExecConfirmation {
            acknowledged: true,
            target: "kind-dev/default/Pod/api-0/container/api".to_string(),
            command: "[\"/bin/sh\"]".to_string(),
        },
    }
}

fn test_summary(id: &str) -> PodExecSessionSummary {
    PodExecSessionSummary {
        id: id.to_string(),
        cluster_context: "kind-dev".to_string(),
        kubeconfig_env_var: None,
        kubeconfig_source_key: None,
        kubeconfig_source_label: None,
        namespace: "default".to_string(),
        pod_name: "api-0".to_string(),
        container: Some("api".to_string()),
        command: vec!["/bin/sh".to_string()],
        attach: false,
        stdin: true,
        tty: true,
        terminal_cols: 100,
        terminal_rows: 32,
        status: PodExecSessionStatus::Running,
        started_at: "2026-06-01T00:00:00Z".to_string(),
        finished_at: None,
        exit_code: None,
        last_error: None,
    }
}

#[test]
fn ended_sessions_keep_their_final_state() {
    let registry = PodExecRegistry::default();
    registry.insert_summary_for_test(test_summary("exited"));
    registry.insert_summary_for_test(test_summary("failed"));

    registry.mark_exited("exited", Some(0));
    registry.mark_error("exited", "stream closed".to_string());
    registry.mark_running("exited");
    registry.mark_error("failed", "attach failed".to_string());
    registry.mark_exited("failed", Some(1));

    let sessions = registry.list();
    let exited = sessions
        .iter()
        .find(|s| s.id == "exited")
        .expect("exited session");
    assert_eq!(exited.status, PodExecSessionStatus::Exited);
    assert_eq!(exited.exit_code, Some(0));
    assert_eq!(exited.last_error, None);
    let failed = sessions
        .iter()
        .find(|s| s.id == "failed")
        .expect("failed session");
    assert_eq!(failed.status, PodExecSessionStatus::Error);
    assert_eq!(failed.exit_code, None);
    assert!(failed.finished_at.is_some());
}

#[test]
fn validates_target_command_confirmation_and_terminal_size() {
    assert!(validate_request(&valid_request()).is_ok());

    assert_eq!(
        validate_request(&PodExecSessionRequest {
            pod_name: " ".to_string(),
            ..valid_request()
        })
        .expect_err("missing target")
        .message,
        "pod exec target is required",
    );
    assert_eq!(
        validate_request(&PodExecSessionRequest {
            command: vec![],
            ..valid_request()
        })
        .expect_err("missing command")
        .message,
        "pod exec command is required",
    );
    assert_eq!(
        validate_request(&PodExecSessionRequest {
            confirmation: crate::models::PodExecConfirmation {
                acknowledged: false,
                ..valid_request().confirmation
            },
            ..valid_request()
        })
        .expect_err("missing confirmation")
        .message,
        "pod exec requires explicit confirmation",
    );
    assert_eq!(
        validate_request(&PodExecSessionRequest {
            terminal_size: PodExecTerminalSize { cols: 0, rows: 24 },
            ..valid_request()
        })
        .expect_err("bad size")
        .message,
        "terminal size must be between 1 and 500 columns and rows",
    );
}

// A stop can race the gap between publishing Started and attaching the task.
// The late task must be cancelled, without reviving the stopped session.
#[tokio::test]
async fn stopped_exec_rejects_a_late_task() {
    let registry = PodExecRegistry::default();
    let (sender, _commands) = tokio::sync::mpsc::channel(1);
    let pending = registry.insert(test_summary("exec-1"), sender);
    assert!(registry.stop("exec-1"));
    let (done, cancelled) = tokio::sync::oneshot::channel::<()>();
    pending.attach(crate::runtime::spawn(async move {
        let _done = done;
        std::future::pending::<()>().await;
    }));
    assert!(
        tokio::time::timeout(std::time::Duration::from_secs(2), cancelled)
            .await
            .unwrap()
            .is_err()
    );
    assert_eq!(registry.list().len(), 0);
}

#[tokio::test]
async fn stdin_is_bounded_and_acknowledged_after_write() {
    use super::registry::{COMMAND_CAPACITY, INPUT_CHUNK_BYTES};
    use futures_util::FutureExt;
    let registry = PodExecRegistry::default();
    let (sender, mut receiver) = tokio::sync::mpsc::channel(COMMAND_CAPACITY);
    let _pending = registry.insert(test_summary("exec-1"), sender);
    assert!(
        registry
            .write_stdin("exec-1", "x".repeat(INPUT_CHUNK_BYTES + 1))
            .await
            .is_err()
    );
    let mut write = Box::pin(registry.write_stdin("exec-1", "input".into()));
    assert!((&mut write).now_or_never().is_none());
    match receiver.recv().await.unwrap() {
        ExecCommand::Stdin {
            data, acknowledged, ..
        } => {
            assert_eq!(data, b"input");
            acknowledged.send(Ok(())).unwrap();
        }
        ExecCommand::Resize(_) => panic!("expected stdin"),
    }
    assert!(write.await.is_ok());
    for _ in 0..COMMAND_CAPACITY {
        assert!(
            registry
                .write_stdin("exec-1", "x".repeat(INPUT_CHUNK_BYTES))
                .now_or_never()
                .is_none()
        );
    }
    assert!(registry.write_stdin("exec-1", "x".into()).await.is_err());
    drop(receiver.recv().await.unwrap());
    assert!(
        registry
            .write_stdin("exec-1", "x".repeat(INPUT_CHUNK_BYTES))
            .now_or_never()
            .is_none()
    );
}

#[tokio::test]
async fn stdin_reports_closed_session_instead_of_success() {
    use super::registry::COMMAND_CAPACITY;
    use futures_util::FutureExt;
    let registry = PodExecRegistry::default();
    let (sender, receiver) = tokio::sync::mpsc::channel(COMMAND_CAPACITY);
    let _pending = registry.insert(test_summary("exec-1"), sender);
    let mut write = Box::pin(registry.write_stdin("exec-1", "input".into()));
    assert!((&mut write).now_or_never().is_none());
    drop(receiver);
    assert!(write.await.is_err());
}

#[test]
fn exact_argv_preserves_whitespace_and_empty_arguments() {
    let mut request = valid_request();
    request.command = vec![
        "/bin/printf".into(),
        "%s".into(),
        " a ".into(),
        String::new(),
    ];
    request.confirmation.command = serde_json::to_string(&request.command).unwrap();
    assert_eq!(
        validate_request(&request).unwrap().0.command,
        request.command
    );
}

#[test]
fn registry_stops_sessions_outside_context_or_source_scope() {
    let registry = PodExecRegistry::default();
    let mut kept = test_summary("exec-kept");
    kept.kubeconfig_source_key = Some("kubeconfigSource=current".to_string());
    let mut wrong_context = test_summary("exec-context");
    wrong_context.cluster_context = "other-context".to_string();
    wrong_context.kubeconfig_source_key = Some("kubeconfigSource=current".to_string());
    let mut wrong_source = test_summary("exec-source");
    wrong_source.kubeconfig_source_key = Some("kubeconfigSource=old".to_string());
    registry.insert_summary_for_test(kept);
    registry.insert_summary_for_test(wrong_context);
    registry.insert_summary_for_test(wrong_source);

    let scope = LiveSessionScope::new(LiveSessionCleanupRequest {
        allowed_cluster_contexts: vec!["kind-dev".to_string()],
        kubeconfig_source_key: "kubeconfigSource=current".to_string(),
    })
    .expect("valid scope");
    let stopped = registry.stop_outside_scope(&scope);

    assert_eq!(
        stopped,
        vec!["exec-context".to_string(), "exec-source".to_string()]
    );
    let remaining = registry.list();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].id, "exec-kept");
}
