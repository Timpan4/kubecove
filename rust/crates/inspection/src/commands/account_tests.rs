use super::*;

fn update(change: KubecoveUserChange) -> KubecoveUserUpdate {
    KubecoveUserUpdate {
        name: "u-1".into(),
        resource_version: Some("7".into()),
        change,
        confirmation: "u-1".into(),
    }
}

const ROUTE: AccessRoute = AccessRoute::Impersonation;

#[test]
fn changes_patch_only_their_own_field_at_the_reviewed_version() {
    let patch = |change| patch_for(&update(change), ROUTE, None).unwrap().unwrap();
    assert_eq!(
        patch(KubecoveUserChange::Block),
        json!({"metadata": {"resourceVersion": "7"}, "spec": {"blocked": true}})
    );
    assert_eq!(
        patch(KubecoveUserChange::Unblock)["spec"],
        json!({"blocked": null})
    );
    assert_eq!(
        patch(KubecoveUserChange::SetGroups {
            groups: vec!["kubecove:viewers".into()]
        })["spec"],
        json!({"groups": ["kubecove:viewers"]})
    );
    assert_eq!(
        patch(KubecoveUserChange::SetGroups { groups: vec![] })["spec"],
        json!({"groups": null})
    );
    let sign_out = patch(KubecoveUserChange::SignOutEverywhere);
    let time = sign_out["spec"]["signInsNotBefore"].as_str().unwrap();
    let time = chrono::DateTime::parse_from_rfc3339(time).unwrap();
    assert!(time <= Utc::now(), "a future time would block new sign-ins");
}

#[test]
fn unsafe_changes_are_refused_before_any_request() {
    let refused = |update: &KubecoveUserUpdate, route, own| patch_for(update, route, own).is_err();
    assert!(refused(
        &update(KubecoveUserChange::Block),
        ROUTE,
        Some("u-1")
    ));
    assert!(!refused(
        &update(KubecoveUserChange::Block),
        ROUTE,
        Some("u-2")
    ));
    for group in ["system:masters", "admins", " kubecove:x", "kubecove:x "] {
        let change = KubecoveUserChange::SetGroups {
            groups: vec![group.into()],
        };
        assert!(refused(&update(change), ROUTE, None), "{group:?}");
    }
    let groups = update(KubecoveUserChange::SetGroups { groups: vec![] });
    assert!(refused(&groups, AccessRoute::ForwardedToken, None));
    let mut stale = update(KubecoveUserChange::Unblock);
    stale.resource_version = None;
    assert!(refused(&stale, ROUTE, None));
    let create = update(KubecoveUserChange::Create {
        issuer: "i".into(),
        subject: "s".into(),
    });
    assert!(refused(&create, ROUTE, None), "the name must be derived");
}

#[tokio::test]
async fn a_host_without_users_refuses_and_a_local_host_reports_no_identity() {
    let store = AccountStore::default();
    let error = list_kubecove_users(State::new(&store)).await.unwrap_err();
    assert_eq!(error.kind, AppErrorKind::UnsupportedOperation);
    let account = get_my_account(None, None, State::new(&store))
        .await
        .unwrap();
    assert_eq!(account.route, AccessRoute::Local);
    assert!(account.user.is_none());
}
