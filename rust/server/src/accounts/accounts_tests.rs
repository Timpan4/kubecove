// Failure modes (ADR 0056): a blocked, deleted, signed-out or regrouped person keeps a
// session, a stream or a usable cookie; a new session trusts a lagging watch; one person's
// change ends another's session; a missing answer from Kubernetes or the provider counts as
// permission; and a refusal that does not say what to do.
use super::*;
use crate::{
    AppState, observe::AuthMode, oidc::mock, oidc::tests::signed_in, security::NetworkPolicy,
};
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, header},
};
use fake_users::{FakeUsers, FakeWorkspaces};
use kubecove_lib::{control::UserEvent, models::IgnoredGroupReason};
use serde_json::{Value, json};
use std::sync::atomic::Ordering;
use tower::ServiceExt;

#[path = "fake_users.rs"]
mod fake_users;

const ORIGIN: &str = "http://localhost:43140";
const STALENESS: Duration = Duration::from_mins(15);

struct Harness {
    state: Arc<AppState>,
    app: Router,
    users: Arc<FakeUsers>,
    provider: mock::MockProvider,
}

struct Person {
    cookie: String,
    credential: String,
    user: String,
}

#[derive(Clone, Copy, PartialEq)]
enum Route {
    Forwarding,
    Impersonation,
}

async fn harness_with(route: Route, auto_create: bool, policy: ImpersonationPolicy) -> Harness {
    let audience = (route == Route::Forwarding).then_some("kubernetes");
    let (oidc, provider) = mock::fixture_configured(ORIGIN, audience, |config| {
        if route == Route::Forwarding {
            return config;
        }
        let rules = claims::ClaimRules {
            strict: true,
            ..claims::ClaimRules::default()
        };
        config
            .with_claims("openid groups offline_access", rules)
            .unwrap()
            .with_group_staleness(STALENESS)
    })
    .await
    .unwrap();
    provider.set_user_claims(json!({"sub": "anna", "name": "Anna", "groups": ["dev"]}));
    let oidc = Arc::new(oidc);
    let sessions = Arc::new(Sessions::new(Duration::from_mins(5), AuthMode::Oidc));
    let users = FakeUsers::new();
    let accounts = Accounts::new(
        Arc::clone(&oidc),
        Arc::clone(&sessions),
        Some(Users {
            directory: UserDirectory::new(Arc::clone(&users) as _, STALENESS),
            workspaces: Arc::new(FakeWorkspaces::default()),
            context: "home".into(),
            namespace: "kubecove".into(),
            auto_create,
            impersonation: (route == Route::Impersonation).then_some(policy),
        }),
    );
    let following = Arc::clone(&accounts);
    tokio::spawn(async move { following.run(None, None).await });
    let state = Arc::new(AppState {
        token: "must-not-authenticate".into(),
        policy: NetworkPolicy {
            hosts: vec!["localhost:43140".into()],
            origins: vec![ORIGIN.into()],
            secure: false,
        },
        sessions,
        credential_store: "encryptedFile".into(),
        access: None,
        oidc: Some(oidc),
        accounts: Some(accounts),
        mcp: None,
    });
    Harness {
        app: crate::router(Arc::clone(&state)),
        state,
        users,
        provider,
    }
}

async fn harness() -> Harness {
    harness_with(Route::Impersonation, true, ImpersonationPolicy::default()).await
}

impl Harness {
    async fn sign_in(&self, subject: &str, groups: &[&str]) -> Person {
        self.provider.set_user_claims(
            json!({"sub": subject, "name": "Same Name", "email": "same@example.com", "groups": groups}),
        );
        let (headers, session) = signed_in(self.state.oidc.as_ref().unwrap()).await;
        Person {
            cookie: headers[header::COOKIE].to_str().unwrap().to_owned(),
            credential: session.credential.0,
            user: user_object_name(&self.provider.base_url, subject),
        }
    }

    async fn post(
        &self,
        path: &str,
        person: &Person,
        resume: Option<&str>,
        body: Value,
    ) -> (StatusCode, Value) {
        let mut request = Request::post(path)
            .header(header::HOST, "localhost:43140")
            .header(header::ORIGIN, ORIGIN)
            .header(header::COOKIE, &person.cookie)
            .header("impersonate-user", "system:admin")
            .header("impersonate-group", "system:masters")
            .header(header::CONTENT_TYPE, "application/json");
        if let Some(resume) = resume {
            request = request.header("x-kubecove-session", resume);
        }
        let response = self
            .app
            .clone()
            .oneshot(request.body(Body::from(body.to_string())).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
    }

    async fn open(&self, person: &Person) -> (StatusCode, Value) {
        self.post(
            "/api/v1/session",
            person,
            None,
            json!({"user": "system:admin", "groups": ["system:masters"]}),
        )
        .await
    }

    async fn session(&self, person: &Person) -> Arc<crate::sessions::Owner> {
        let (status, body) = self.open(person).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        self.state
            .sessions
            .owner(body["resumeToken"].as_str().unwrap())
            .await
            .unwrap()
    }

    async fn refused(&self, person: &Person) -> Value {
        let (status, body) = self.open(person).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
        body["access"].clone()
    }
}

/// Far below the five-minute reconnect grace.
async fn ended(owner: &crate::sessions::Owner) {
    tokio::time::timeout(Duration::from_secs(5), owner.ended.cancelled())
        .await
        .expect("revocation must not wait for the reconnect grace");
    assert!(owner.access_changed());
    assert!(owner.backend.scope.effective_identity().is_none());
    assert!(owner.backend.scope.bearer().is_none());
}

fn groups(owner: &crate::sessions::Owner) -> Vec<String> {
    owner
        .backend
        .scope
        .effective_identity()
        .unwrap()
        .groups()
        .to_vec()
}

#[tokio::test]
async fn people_with_the_same_name_stay_apart_and_client_identity_fields_do_nothing() {
    let harness = harness().await;
    let anna = harness.sign_in("anna", &["dev"]).await;
    let bob = harness.sign_in("bob", &["ops", "system:masters"]).await;
    assert_ne!(anna.user, bob.user);
    let anna_session = harness.session(&anna).await;
    let bob_session = harness.session(&bob).await;
    assert_eq!(groups(&anna_session), ["dev"]);
    assert_eq!(groups(&bob_session), ["ops"]);
    let identity = anna_session.backend.scope.effective_identity().unwrap();
    assert_eq!(identity.username(), "kubecove:user");
    assert_eq!(identity.subject(), "anna");
    assert!(!Arc::ptr_eq(
        &anna_session.backend.scope,
        &bob_session.backend.scope
    ));
    assert_eq!(harness.users.users.lock().unwrap().len(), 2);

    // Bob cannot use Anna's session.
    for (path, body) in [
        ("/api/v1/invoke/get_my_account", json!({})),
        ("/api/v1/channels/1/close", json!({})),
        ("/api/v1/session/close", json!({})),
    ] {
        let (status, _) = harness
            .post(path, &bob, Some(&anna_session.resume_token), body)
            .await;
        assert_eq!(status, StatusCode::CONFLICT, "{path}");
    }
    let (status, _) = harness
        .post(
            "/api/v1/session",
            &bob,
            None,
            json!({"resumeToken": anna_session.resume_token}),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT);

    // Blocking Bob leaves Anna alone.
    harness.users.edit(&bob.user, |user| user.blocked = true);
    ended(&bob_session).await;
    assert!(!anna_session.ended.is_cancelled());
}

#[tokio::test]
async fn blocking_ends_sessions_at_once_and_unblocking_needs_no_new_sign_in() {
    let harness = harness().await;
    let anna = harness.sign_in("anna", &["dev"]).await;
    let first = harness.session(&anna).await;
    let second = harness.session(&anna).await;
    // A request that never finishes must not delay the revocation.
    let _in_flight = first.request_gate.read().await;
    let mut channel_closed = false;
    harness.users.edit(&anna.user, |user| user.blocked = true);
    ended(&first).await;
    ended(&second).await;
    for _ in 0..100 {
        channel_closed = first.channels.channel::<u8>(1).send(1).is_err();
        if channel_closed {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        channel_closed,
        "streams must close while a request still holds the gate"
    );
    let refusal = harness.refused(&anna).await;
    assert_eq!(refusal["reason"], "blocked");
    // An old tab cannot resume either.
    let (status, _) = harness
        .post(
            "/api/v1/session",
            &anna,
            None,
            json!({"resumeToken": first.resume_token}),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    harness.users.edit(&anna.user, |user| user.blocked = false);
    harness.session(&anna).await;
}

#[tokio::test]
async fn deleting_a_user_or_advancing_sign_ins_revokes_the_old_cookie() {
    for deletes in [true, false] {
        let harness = harness().await;
        let anna = harness.sign_in("anna", &["dev"]).await;
        let session = harness.session(&anna).await;
        // Signed in on another device, with no open session.
        let idle = harness.sign_in("anna", &["dev"]).await;
        let _ = harness.open(&idle).await;
        if deletes {
            harness.users.delete(&anna.user);
        } else {
            harness.users.edit(&anna.user, |user| {
                user.not_before_unix = Some(i64::MAX);
            });
        }
        ended(&session).await;
        for person in [&anna, &idle] {
            let (status, _) = harness.open(person).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "deletes: {deletes}");
        }
        let again = harness.sign_in("anna", &["dev"]).await;
        if deletes {
            // Automatic creation gives a new sign-in a clean user.
            harness.session(&again).await;
        } else {
            // A future time also refuses sign-ins made before it.
            let (status, _) = harness.open(&again).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED);
        }
    }
}

#[tokio::test]
async fn an_object_recreated_with_the_same_name_does_not_revive_a_sign_in() {
    let harness = harness().await;
    let anna = harness.sign_in("anna", &["dev"]).await;
    harness.session(&anna).await;
    harness.users.lagging.store(true, Ordering::SeqCst);
    harness.users.users.lock().unwrap().clear();
    harness.users.insert(&harness.provider.base_url, "anna");
    let (status, _) = harness.open(&anna).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn a_new_session_reads_the_user_instead_of_trusting_a_lagging_watch() {
    let harness = harness().await;
    let anna = harness.sign_in("anna", &["dev"]).await;
    let open = harness.session(&anna).await;
    harness.users.lagging.store(true, Ordering::SeqCst);
    harness.users.edit(&anna.user, |user| user.blocked = true);
    assert_eq!(harness.refused(&anna).await["reason"], "blocked");
    // The direct read also ends the session the watch did not reach.
    ended(&open).await;
}

#[tokio::test]
async fn group_changes_end_the_session_but_other_renewals_do_not() {
    let harness = harness().await;
    let oidc = harness.state.oidc.as_ref().unwrap();
    let anna = harness.sign_in("anna", &["dev"]).await;
    let session = harness.session(&anna).await;
    let renew = async || {
        oidc.age_claims_for_test(&anna.credential, STALENESS.as_secs() - 30);
        let before = harness.provider.refreshes();
        oidc.ensure_fresh(&anna.credential).await.unwrap();
        assert_eq!(harness.provider.refreshes(), before + 1);
        harness.state.accounts.as_ref().unwrap().reconcile().await;
    };
    // The same groups in another order, with a new display name.
    harness
        .provider
        .set_user_claims(json!({"sub": "anna", "name": "Anna B", "groups": ["dev", "dev"]}));
    renew().await;
    assert!(!session.ended.is_cancelled());
    // An assignment by an admin changes who Kubernetes sees.
    harness.users.edit(&anna.user, |user| {
        user.groups = vec!["kubecove:editors".into()];
    });
    ended(&session).await;
    let session = harness.session(&anna).await;
    assert_eq!(groups(&session), ["dev", "kubecove:editors"]);
    harness
        .provider
        .set_user_claims(json!({"sub": "anna", "groups": []}));
    renew().await;
    ended(&session).await;
    let session = harness.session(&anna).await;
    assert_eq!(groups(&session), ["kubecove:editors"]);
}

#[tokio::test]
async fn omitted_groups_and_provider_outages_keep_the_last_groups_only_until_the_limit() {
    for outage in [true, false] {
        let harness = harness().await;
        let oidc = harness.state.oidc.as_ref().unwrap();
        let anna = harness.sign_in("anna", &["dev"]).await;
        let session = harness.session(&anna).await;
        if outage {
            harness
                .provider
                .set_claim_mode(mock::ClaimMode::RefreshUnavailable);
        } else {
            harness.provider.set_user_claims(json!({"sub": "anna"}));
        }
        oidc.age_claims_for_test(&anna.credential, STALENESS.as_secs() - 30);
        oidc.ensure_fresh(&anna.credential).await.unwrap();
        harness.state.accounts.as_ref().unwrap().reconcile().await;
        assert!(!session.ended.is_cancelled(), "outage: {outage}");
        assert_eq!(groups(&session), ["dev"], "omitted is not empty");
        oidc.age_claims_for_test(&anna.credential, 31);
        harness.state.accounts.as_ref().unwrap().reconcile().await;
        ended(&session).await;
        assert_eq!(harness.refused(&anna).await["reason"], "groupsStale");
        // Recovery needs no new sign-in.
        harness.provider.set_claim_mode(mock::ClaimMode::Valid);
        harness
            .provider
            .set_user_claims(json!({"sub": "anna", "groups": ["dev"]}));
        harness.session(&anna).await;
    }
}

#[tokio::test]
async fn a_refused_renewal_ends_the_sign_in_at_the_limit() {
    let harness = harness().await;
    let oidc = harness.state.oidc.as_ref().unwrap();
    let anna = harness.sign_in("anna", &["dev"]).await;
    let session = harness.session(&anna).await;
    harness
        .provider
        .set_claim_mode(mock::ClaimMode::RefreshRefused);
    oidc.age_claims_for_test(&anna.credential, STALENESS.as_secs() + 1);
    assert!(oidc.ensure_fresh(&anna.credential).await.is_err());
    ended(&session).await;
    let (status, _) = harness.open(&anna).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn sign_out_everywhere_ends_only_the_callers_sign_ins() {
    for route in [Route::Impersonation, Route::Forwarding] {
        let harness = harness_with(route, true, ImpersonationPolicy::default()).await;
        let laptop = harness.sign_in("anna", &["dev"]).await;
        let phone = harness.sign_in("anna", &["dev"]).await;
        let bob = harness.sign_in("bob", &["dev"]).await;
        let laptop_session = harness.session(&laptop).await;
        let phone_session = harness.session(&phone).await;
        let bob_session = harness.session(&bob).await;
        let (status, _) = harness
            .post("/api/v1/oidc/logout-everywhere", &laptop, None, json!({}))
            .await;
        assert_eq!(status, StatusCode::OK);
        ended(&laptop_session).await;
        ended(&phone_session).await;
        for person in [&laptop, &phone] {
            let (status, _) = harness.open(person).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED);
        }
        assert!(!bob_session.ended.is_cancelled());
        harness.session(&bob).await;
    }
}

#[tokio::test]
async fn an_ordinary_sign_out_also_ends_the_other_tabs_of_that_sign_in() {
    let harness = harness().await;
    let anna = harness.sign_in("anna", &["dev"]).await;
    let phone = harness.sign_in("anna", &["dev"]).await;
    let first = harness.session(&anna).await;
    let second = harness.session(&anna).await;
    let phone_session = harness.session(&phone).await;
    let (status, _) = harness
        .post(
            "/api/v1/oidc/logout",
            &anna,
            Some(&first.resume_token),
            json!({}),
        )
        .await;
    assert_eq!(status, StatusCode::OK);
    ended(&second).await;
    assert!(first.ended.is_cancelled());
    assert!(!phone_session.ended.is_cancelled());
}

#[tokio::test]
async fn without_automatic_creation_a_person_waits_for_an_admin() {
    let harness = harness_with(Route::Impersonation, false, ImpersonationPolicy::default()).await;
    let anna = harness.sign_in("anna", &["dev"]).await;
    let refusal = harness.refused(&anna).await;
    assert_eq!(refusal["reason"], "userNotCreated");
    assert!(
        refusal["message"]
            .as_str()
            .unwrap()
            .contains("Ask an admin to create your user")
    );
    assert_eq!(refusal["user"]["userName"], anna.user);
    assert_eq!(refusal["user"]["subject"], "anna");
    assert_eq!(refusal["user"]["issuer"], harness.provider.base_url);
    assert_eq!(refusal["user"]["usersNamespace"], "kubecove");
    assert!(harness.users.users.lock().unwrap().is_empty());
    let waiting = harness.state.accounts.as_ref().unwrap().waiting();
    assert_eq!(waiting.len(), 1);
    assert!(!waiting[0].exists);

    harness.users.insert(&harness.provider.base_url, "anna");
    harness.session(&anna).await;
    assert!(
        harness
            .state
            .accounts
            .as_ref()
            .unwrap()
            .waiting()
            .is_empty()
    );
}

#[tokio::test]
async fn people_without_groups_are_refused_and_admins_see_them_waiting() {
    let harness = harness().await;
    let anna = harness
        .sign_in("anna", &["system:masters", "kubecove:admins"])
        .await;
    let refusal = harness.refused(&anna).await;
    assert_eq!(refusal["reason"], "noAccess");
    assert_eq!(
        refusal["user"]["ignoredGroups"].as_array().unwrap().len(),
        2
    );
    let waiting = harness.state.accounts.as_ref().unwrap().waiting();
    assert!(waiting[0].exists);
    assert_eq!(
        waiting[0].user.ignored_groups[0].reason,
        IgnoredGroupReason::ReservedName
    );
    // The status names the person, but does not claim that they got in.
    tokio::time::sleep(Duration::from_millis(50)).await;
    {
        let recorded = harness.users.recorded.lock().unwrap();
        assert_eq!(recorded.len(), 1);
        assert_eq!(recorded[0].1.as_deref(), Some("Same Name"));
        assert!(recorded[0].2.is_none());
    }
    harness.users.edit(&anna.user, |user| {
        user.groups = vec!["kubecove:viewers".into()];
    });
    let session = harness.session(&anna).await;
    assert_eq!(groups(&session), ["kubecove:viewers"]);
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(harness.users.recorded.lock().unwrap()[1].2.is_some());
}

#[tokio::test]
async fn an_object_of_another_identity_refuses_the_sign_in() {
    let harness = harness().await;
    let anna = harness.sign_in("anna", &["dev"]).await;
    let mut other = harness.users.insert(&harness.provider.base_url, "mallory");
    other.name.clone_from(&anna.user);
    harness
        .users
        .users
        .lock()
        .unwrap()
        .insert(anna.user.clone(), other);
    assert_eq!(harness.refused(&anna).await["reason"], "identityConflict");
}

#[tokio::test]
async fn nothing_opens_while_users_cannot_be_read_and_long_outages_end_sessions() {
    let harness = harness().await;
    let anna = harness.sign_in("anna", &["dev"]).await;
    let session = harness.session(&anna).await;
    harness.users.down.store(true, Ordering::SeqCst);
    assert_eq!(
        harness.refused(&anna).await["reason"],
        "directoryUnavailable"
    );
    assert!(!session.ended.is_cancelled(), "a short outage is tolerated");
    let accounts = harness.state.accounts.as_ref().unwrap();
    accounts
        .users
        .as_ref()
        .unwrap()
        .directory
        .forget_contact_for_test();
    accounts.reconcile().await;
    ended(&session).await;
    // The sign-in survives, so access returns with the directory.
    assert!(
        harness
            .state
            .oidc
            .as_ref()
            .unwrap()
            .sign_in(&anna.credential)
            .is_ok()
    );
}

#[tokio::test]
async fn an_unsafe_server_account_closes_every_session() {
    let harness = harness().await;
    let anna = harness.sign_in("anna", &["dev"]).await;
    let session = harness.session(&anna).await;
    let accounts = harness.state.accounts.as_ref().unwrap();
    accounts.users.as_ref().unwrap().directory.set_unsafe(true);
    ended(&session).await;
    assert_eq!(
        harness.refused(&anna).await["reason"],
        "directoryUnavailable"
    );
}

#[tokio::test]
async fn forwarding_uses_users_only_to_block_and_never_needs_groups() {
    let harness = harness_with(Route::Forwarding, true, ImpersonationPolicy::default()).await;
    let anna = harness.sign_in("anna", &[]).await;
    let session = harness.session(&anna).await;
    assert!(session.backend.scope.bearer().is_some());
    assert!(session.backend.scope.effective_identity().is_none());
    // Kubernetes reads the token here, so an assigned group changes nothing.
    harness.users.edit(&anna.user, |user| {
        user.groups = vec!["kubecove:editors".into()];
    });
    harness.state.accounts.as_ref().unwrap().reconcile().await;
    assert!(!session.ended.is_cancelled());
    harness.users.edit(&anna.user, |user| user.blocked = true);
    ended(&session).await;
    assert_eq!(harness.refused(&anna).await["reason"], "blocked");
}

#[tokio::test]
async fn forwarding_ends_a_session_whose_token_lost_a_group_or_expired() {
    let harness = harness_with(Route::Forwarding, true, ImpersonationPolicy::default()).await;
    let oidc = harness.state.oidc.as_ref().unwrap();
    let accounts = harness.state.accounts.as_ref().unwrap();
    let anna = harness.sign_in("anna", &["dev", "admin"]).await;
    let session = harness.session(&anna).await;
    let renew = async |groups: &[&str]| {
        harness
            .provider
            .set_user_claims(json!({"sub": "anna", "name": "Anna B", "groups": groups}));
        oidc.expire_id_token_for_test(&anna.credential, 5);
        oidc.ensure_fresh(&anna.credential).await.unwrap();
        accounts.reconcile().await;
    };
    renew(&["admin", "dev"]).await;
    assert!(!session.ended.is_cancelled());
    // Open streams were authorized with the group that is gone now.
    renew(&["dev"]).await;
    ended(&session).await;
    let session = harness.session(&anna).await;
    oidc.expire_id_token_for_test(&anna.credential, 0);
    accounts.reconcile().await;
    ended(&session).await;
}

#[tokio::test]
async fn a_slow_read_does_not_bring_a_deleted_user_back() {
    let users = FakeUsers::new();
    let directory = UserDirectory::new(Arc::clone(&users) as _, STALENESS);
    let read = users.insert("https://id.example.com/", "anna");
    let name = read.name.clone();
    directory.apply(UserEvent::Changed(read.clone()));
    directory.apply(UserEvent::Deleted {
        name: name.clone(),
        version: Some("9".into()),
    });
    directory.store_read(read.clone());
    assert!(directory.get(&name).is_none());
    // The next object with this name is newer than anything the watch reported.
    directory.store_read(UserRecord {
        resource_version: Some("10".into()),
        ..read
    });
    assert!(directory.get(&name).is_some());
}

#[tokio::test]
async fn my_account_shows_the_person_and_only_their_sessions() {
    use kubecove_lib::commands::AccountProvider;
    let harness = harness().await;
    let anna = harness.sign_in("anna", &["dev", "system:masters"]).await;
    let bob = harness.sign_in("bob", &["dev"]).await;
    let session = harness.session(&anna).await;
    harness.session(&anna).await;
    harness.session(&bob).await;
    let account = SessionAccount {
        sessions: Arc::downgrade(&harness.state.sessions),
        session: session.session_id,
        resume_token: session.resume_token.clone(),
        subject: session.subject().map(str::to_owned),
    };
    let facts = account.facts().await;
    assert_eq!(facts.route, AccessRoute::Impersonation);
    assert_eq!(facts.sessions.len(), 2);
    assert_eq!(
        facts
            .sessions
            .iter()
            .filter(|session| session.current)
            .count(),
        1
    );
    let user = facts.user.unwrap();
    assert_eq!(user.subject, "anna");
    assert_eq!(user.ignored_groups.len(), 1);
    assert_eq!(facts.users.unwrap().namespace, "kubecove");
}

#[tokio::test]
async fn malformed_groups_refuse_the_sign_in_and_scopes_are_requested() {
    let harness = harness().await;
    let oidc = harness.state.oidc.as_ref().unwrap();
    harness
        .provider
        .set_user_claims(json!({"sub": "anna", "groups": {"dev": true}}));
    let (headers, callback) = crate::oidc::tests::pending_callback(oidc).await;
    let response = oidc.callback(&headers, callback).await.unwrap();
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        harness.provider.requested_scopes().as_deref(),
        Some("openid groups offline_access")
    );
}

#[tokio::test]
async fn saved_workspaces_follow_the_person_and_never_the_request() {
    let harness = harness().await;
    let anna = harness.sign_in("anna", &["dev"]).await;
    let bob = harness.sign_in("bob", &["dev"]).await;
    let first = harness.session(&anna).await.resume_token.clone();
    let bobs = harness.session(&bob).await.resume_token.clone();
    let invoke = async |person: &Person, session: &str, command: &str, args: Value| {
        let path = format!("/api/v1/invoke/{command}");
        harness.post(&path, person, Some(session), args).await
    };
    let document = json!({"id": "w1", "name": "Payments"});
    let update = json!({"id": "w1", "base": null, "document": document, "user": bob.user});
    let args = json!({"update": update, "user": bob.user, "owner": bob.user});
    let (status, saved) = invoke(&anna, &first, "save_my_workspace", args).await;
    assert_eq!(status, StatusCode::OK, "{saved}");
    assert_eq!(saved["outcome"], "saved");

    let (_, list) = invoke(
        &bob,
        &bobs,
        "list_my_workspaces",
        json!({"user": anna.user}),
    )
    .await;
    assert_eq!(list, json!({"available": true, "workspaces": []}));
    let (status, _) = invoke(&bob, &bobs, "delete_my_workspace", json!({"id": "w1"})).await;
    assert_eq!(status, StatusCode::OK);

    // Another browser of the same person, with its own sign-in.
    let elsewhere = harness.sign_in("anna", &["dev"]).await;
    let session = harness.session(&elsewhere).await;
    let second = session.resume_token.clone();
    let (_, list) = invoke(&elsewhere, &second, "list_my_workspaces", json!({})).await;
    assert_eq!(list["workspaces"][0]["document"], document);

    harness.users.edit(&anna.user, |user| user.blocked = true);
    ended(&session).await;
    let (status, _) = invoke(&elsewhere, &second, "list_my_workspaces", json!({})).await;
    assert_ne!(status, StatusCode::OK);
}

#[tokio::test]
async fn a_blocked_user_loses_workspaces_even_before_the_session_ends() {
    let harness = harness().await;
    let anna = harness.sign_in("anna", &["dev"]).await;
    let session = harness.session(&anna).await;
    let accounts = harness.state.accounts.as_ref().unwrap();
    let owner = || accounts.workspace_owner(&session.resume_token, "anna");
    assert_eq!(owner().unwrap().unwrap().user.name, anna.user);
    let directory = &accounts.users.as_ref().unwrap().directory;
    let mut blocked = directory.get(&anna.user).unwrap();
    blocked.blocked = true;
    directory.apply(UserEvent::Changed(blocked));
    assert!(owner().is_err());
    assert!(
        accounts
            .workspace_owner(&session.resume_token, "bob")
            .is_err()
    );
}
