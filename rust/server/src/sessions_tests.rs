use super::*;

fn sessions(grace: Duration) -> Arc<Sessions> {
    Arc::new(Sessions::new(grace, AuthMode::Token))
}

#[tokio::test(start_paused = true)]
async fn sessions_run_side_by_side_and_close_alone() {
    let sessions = sessions(Duration::from_mins(5));
    let alice = sessions.authenticate_as(None, Some("alice")).await.unwrap();
    let bob = sessions.authenticate_as(None, Some("bob")).await.unwrap();
    let alice_owner = sessions.owner(&alice.resume_token).await.unwrap();
    let bob_owner = sessions.owner(&bob.resume_token).await.unwrap();
    assert!(!alice_owner.ended.is_cancelled());
    assert!(!Arc::ptr_eq(
        &alice_owner.backend.scope,
        &bob_owner.backend.scope
    ));

    assert!(
        sessions
            .owner_as(&alice.resume_token, Some("bob"))
            .await
            .is_err()
    );

    sessions
        .close(&alice.resume_token, CloseReason::Client)
        .await
        .unwrap();
    assert!(alice_owner.ended.is_cancelled());
    assert!(sessions.owner(&alice.resume_token).await.is_err());
    assert!(!bob_owner.ended.is_cancelled());
    assert!(
        sessions
            .owner_as(&bob.resume_token, Some("bob"))
            .await
            .is_ok()
    );
}

#[tokio::test(start_paused = true)]
async fn a_close_waiting_on_a_request_holds_up_no_other_login() {
    let sessions = sessions(Duration::from_mins(5));
    let alice = sessions.authenticate_as(None, None).await.unwrap();
    let alice_owner = sessions.owner(&alice.resume_token).await.unwrap();
    alice_owner
        .backend
        .scope
        .set_bearer(Some(("alice", u64::MAX)));
    let in_flight = alice_owner.request_gate.read().await;

    let closing = {
        let sessions = Arc::clone(&sessions);
        let resume = alice.resume_token.clone();
        tokio::spawn(async move { sessions.close(&resume, CloseReason::Client).await })
    };
    alice_owner.ended.cancelled().await;
    assert_permanently_revoked(&alice_owner);

    let bob =
        tokio::time::timeout(Duration::from_secs(1), sessions.authenticate_as(None, None)).await;
    assert!(
        bob.is_ok_and(|bob| bob.is_ok()),
        "login waited for another session's cleanup"
    );
    assert!(!closing.is_finished());
    // Retirement must already be visible even though cleanup is waiting.
    assert!(sessions.owner(&alice.resume_token).await.is_err());
    assert!(
        sessions
            .close(&alice.resume_token, CloseReason::Client)
            .await
            .is_err()
    );

    drop(in_flight);
    closing.await.unwrap().unwrap();
}

fn assert_permanently_revoked(owner: &Owner) {
    assert!(owner.backend.scope.bearer().is_none());
    owner
        .backend
        .scope
        .set_bearer(Some(("late-refresh", u64::MAX)));
    assert!(owner.backend.scope.bearer().is_none());
}

#[tokio::test(start_paused = true)]
async fn closing_one_session_preserves_a_sibling_for_the_same_subject_until_shutdown() {
    let sessions = sessions(Duration::from_mins(5));
    let first = sessions.authenticate_as(None, Some("alice")).await.unwrap();
    let second = sessions.authenticate_as(None, Some("alice")).await.unwrap();
    let first = sessions.owner(&first.resume_token).await.unwrap();
    let second = sessions.owner(&second.resume_token).await.unwrap();
    for owner in [&first, &second] {
        owner.backend.scope.set_bearer(Some(("current", u64::MAX)));
    }
    sessions
        .close(&first.resume_token, CloseReason::Client)
        .await
        .unwrap();
    assert_permanently_revoked(&first);
    assert_eq!(
        second.backend.scope.bearer().as_deref(),
        Some("Bearer current")
    );
    sessions.shutdown().await;
    assert_permanently_revoked(&second);
}

// Failure mode: one user sees rows that Kubernetes returned for another user's
// credentials, because both sessions name the same source and context.
#[tokio::test]
async fn two_identities_with_the_same_source_and_context_share_no_rows() {
    use kubecove_lib::models::NamespaceSummary;
    let sessions = sessions(Duration::from_mins(5));
    let mut served = Vec::new();
    for subject in ["alice", "bob"] {
        let info = sessions.authenticate_as(None, Some(subject)).await.unwrap();
        let owner = sessions.owner(&info.resume_token).await.unwrap();
        assert_eq!(owner.backend.scope.credential_namespace(), Some(subject));
        let namespaces = owner
            .backend
            .live_store
            .namespaces("source".into(), "prod".into(), move || async move {
                Ok(vec![NamespaceSummary {
                    name: format!("{subject}-only"),
                    age: String::new(),
                    created_at: None,
                }])
            })
            .await
            .unwrap();
        served.push(namespaces[0].name.clone());
    }
    assert_eq!(served, ["alice-only", "bob-only"]);
}

#[tokio::test]
async fn diagnostics_belong_to_their_session() {
    use kubecove_lib::commands::{
        get_backend_diagnostics, record_backend_error, set_backend_diagnostics_enabled,
    };
    let alice = BackendState::default();
    let bob = BackendState::default();
    bob.scoped(async { set_backend_diagnostics_enabled(true) })
        .await
        .unwrap();
    alice
        .scoped(async {
            set_backend_diagnostics_enabled(true).unwrap();
            record_backend_error("list_namespaces", std::time::Instant::now(), "forbidden");
        })
        .await;
    assert_eq!(
        alice
            .scoped(async { get_backend_diagnostics() })
            .await
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        bob.scoped(async { get_backend_diagnostics() })
            .await
            .unwrap()
            .len(),
        0
    );
}

// Watches, exec and port-forwards build their clients inside tasks that the
// library starts with runtime::spawn. Without the session's scope there, a
// forwarding server refuses to build them.
#[tokio::test]
async fn library_tasks_keep_the_session_scope() {
    use kubecove_lib::commands::SessionScope;
    let backend = BackendState::default();
    let (sender, receiver) = tokio::sync::oneshot::channel();
    backend
        .scoped(async {
            kubecove_lib::runtime::spawn(async move {
                let _ = sender.send(SessionScope::current());
            });
        })
        .await;
    let seen = receiver.await.unwrap().expect("a scope in the task");
    assert!(Arc::ptr_eq(&seen, &backend.scope));
}

#[tokio::test(start_paused = true)]
async fn reconnect_invalidates_the_old_disconnect_timer_and_expiry_revokes_access() {
    let logs = crate::observe::capture::Captured::default();
    let _logging = logs.install();
    let grace = Duration::from_mins(5);
    let sessions = sessions(grace);
    let info = sessions.authenticate_as(None, None).await.unwrap();
    let owner = sessions.owner(&info.resume_token).await.unwrap();
    owner.backend.scope.set_bearer(Some(("current", u64::MAX)));
    let first_socket = sessions.connect(&owner).await;
    sessions
        .disconnected(Arc::clone(&owner), first_socket)
        .await;
    tokio::task::yield_now().await;
    let second_socket = sessions.connect(&owner).await;
    tokio::time::advance(grace).await;
    tokio::task::yield_now().await;
    assert!(!owner.ended.is_cancelled());
    assert!(owner.backend.scope.bearer().is_some());
    assert!(sessions.owner(&info.resume_token).await.is_ok());
    assert_eq!(
        logs.named("session_expired"),
        Vec::<serde_json::Value>::new()
    );
    sessions
        .disconnected(Arc::clone(&owner), second_socket)
        .await;
    tokio::task::yield_now().await;
    tokio::time::advance(grace).await;
    owner.ended.cancelled().await;
    assert_permanently_revoked(&owner);
    assert!(sessions.owner(&info.resume_token).await.is_err());
    let expired = logs.named("session_expired");
    assert_eq!(expired.len(), 1);
    assert_eq!(
        expired[0]["session_id"],
        logs.named("session_opened")[0]["session_id"]
    );
    assert_eq!(expired[0]["grace_seconds"], 300);
    assert!(!logs.text().contains(&info.resume_token));
}

#[tokio::test(start_paused = true)]
async fn zero_grace_stops_on_disconnect_and_login_without_socket_eventually_expires() {
    let sessions = sessions(Duration::ZERO);
    let info = sessions.authenticate_as(None, None).await.unwrap();
    let owner = sessions.owner(&info.resume_token).await.unwrap();
    let socket = sessions.connect(&owner).await;
    sessions.disconnected(Arc::clone(&owner), socket).await;
    owner.ended.cancelled().await;
    assert!(sessions.owner(&info.resume_token).await.is_err());
}
