use super::*;

fn claims(groups: &[&str], username: Option<&str>) -> UserClaims {
    UserClaims {
        groups: GroupsClaim::Present(groups.iter().map(|group| (*group).to_owned()).collect()),
        username: username.map(str::to_owned),
        display_name: None,
    }
}

fn user(username: Option<&str>, groups: &[&str]) -> UserRecord {
    UserRecord {
        name: "u-1".into(),
        uid: "1".into(),
        resource_version: None,
        issuer: "i".into(),
        subject: "s".into(),
        kubernetes_username: username.map(str::to_owned),
        groups: groups.iter().map(|group| (*group).to_owned()).collect(),
        blocked: false,
        sign_ins_not_before: None,
        not_before_unix: None,
        display_name: None,
        last_sign_in_time: None,
    }
}

fn groups_of(policy: &ImpersonationPolicy, claims: &UserClaims, user: &UserRecord) -> Vec<String> {
    policy
        .evaluate("s", claims, user)
        .identities
        .unwrap()
        .home()
        .groups()
        .to_vec()
}

#[test]
fn reserved_and_altered_groups_never_reach_kubernetes() {
    let policy = ImpersonationPolicy::default();
    let evaluation = policy.evaluate(
        "s",
        &claims(
            &[
                "dev",
                "dev",
                "system:masters",
                " system:masters",
                "system:masters ",
                "\tsystem:masters",
                "system:nodes",
                "system:serviceaccounts",
                "system:serviceaccount:kube-system:x",
                "kubecove:viewers",
                "grüppe",
                "",
                "a\nb",
                // Kubernetes compares exactly, so another case is an ordinary name.
                "System:masters",
            ],
            None,
        ),
        &user(None, &[]),
    );
    assert_eq!(
        evaluation.identities.unwrap().home().groups(),
        ["System:masters", "dev"]
    );
    let reasons = evaluation
        .ignored_groups
        .iter()
        .map(|group| group.reason)
        .collect::<Vec<_>>();
    assert_eq!(reasons.len(), 11);
    assert_eq!(
        reasons
            .iter()
            .filter(|reason| **reason == IgnoredGroupReason::ReservedName)
            .count(),
        5
    );
}

#[test]
fn a_prefix_applies_before_the_reserved_name_check() {
    let prefixed = ImpersonationPolicy {
        groups_prefix: "oidc:".into(),
        ..ImpersonationPolicy::default()
    };
    let claims_with = claims(&["dev", "system:masters", "kubecove:viewers"], None);
    assert_eq!(
        groups_of(&prefixed, &claims_with, &user(None, &["kubecove:editors"])),
        ["kubecove:editors", "oidc:dev", "oidc:system:masters"],
        "a prefixed system name is an ordinary name; a provider never supplies kubecove groups"
    );
    // The prefix and the group must not form a reserved name together.
    let split = ImpersonationPolicy {
        groups_prefix: "sys".into(),
        ..ImpersonationPolicy::default()
    };
    let evaluation = split.evaluate("s", &claims(&["tem:masters"], None), &user(None, &[]));
    assert_eq!(
        evaluation.identities.unwrap_err(),
        AccessRefusalReason::NoAccess
    );
}

#[test]
fn usernames_come_from_the_user_then_the_claim_and_never_fall_back() {
    let policy = ImpersonationPolicy {
        username_claim: true,
        ..ImpersonationPolicy::default()
    };
    let username = |claimed: Option<&str>, assigned: Option<&str>| {
        policy
            .evaluate("s", &claims(&["dev"], claimed), &user(assigned, &[]))
            .identities
            .map(|identities| Arc::clone(identities.home()))
            .map(|identity| identity.username().to_owned())
    };
    assert_eq!(username(Some("claim"), Some("anna")).unwrap(), "anna");
    assert_eq!(username(Some("claim"), None).unwrap(), "claim");
    for (claimed, assigned) in [
        (None, None),
        (Some(""), None),
        (Some("system:admin"), None),
        (Some(" system:admin"), None),
        (Some(PLACEHOLDER_USERNAME), None),
        (Some("claim"), Some("system:kube-scheduler")),
        (Some("claim"), Some("kubecove:root")),
        (Some("claim"), Some("ann\u{e4}")),
    ] {
        assert_eq!(
            username(claimed, assigned).unwrap_err(),
            AccessRefusalReason::InvalidIdentity,
            "{claimed:?} {assigned:?}"
        );
    }
    let evaluation =
        ImpersonationPolicy::default().evaluate("s\n", &claims(&["dev"], None), &user(None, &[]));
    assert_eq!(
        evaluation.identities.unwrap_err(),
        AccessRefusalReason::InvalidIdentity,
        "the audit subject must arrive intact"
    );
}

#[test]
fn nobody_gets_access_without_a_name_a_group_or_an_explicit_default() {
    let nothing = claims(&[], None);
    let closed = ImpersonationPolicy::default();
    assert_eq!(
        closed
            .evaluate("s", &nothing, &user(None, &[]))
            .identities
            .map(|identities| Arc::clone(identities.home()))
            .unwrap_err(),
        AccessRefusalReason::NoAccess
    );
    assert!(
        closed
            .evaluate("s", &nothing, &user(Some("anna"), &[]))
            .identities
            .map(|identities| Arc::clone(identities.home()))
            .is_ok()
    );
    let open = ImpersonationPolicy {
        default_group: Some("kubecove:viewers".into()),
        ..ImpersonationPolicy::default()
    };
    assert_eq!(
        groups_of(&open, &nothing, &user(None, &[])),
        ["kubecove:viewers"]
    );
}

#[test]
fn an_allowlist_restricts_groups_and_usernames() {
    let policy = ImpersonationPolicy {
        allowlist: Some(Allowlist {
            users: [PLACEHOLDER_USERNAME.to_owned()].into(),
            groups: ["dev".to_owned()].into(),
        }),
        ..ImpersonationPolicy::default()
    };
    let evaluation = policy.evaluate(
        "s",
        &claims(&["dev", "admins"], None),
        &user(None, &["kubecove:editors"]),
    );
    assert_eq!(evaluation.identities.unwrap().home().groups(), ["dev"]);
    assert_eq!(
        evaluation
            .ignored_groups
            .iter()
            .map(|group| (group.name.as_str(), group.reason))
            .collect::<Vec<_>>(),
        [
            ("admins", IgnoredGroupReason::NotAllowed),
            ("kubecove:editors", IgnoredGroupReason::NotAllowed),
        ]
    );
    let evaluation = policy.evaluate("s", &claims(&["dev"], None), &user(Some("anna"), &[]));
    assert_eq!(
        evaluation.identities.unwrap_err(),
        AccessRefusalReason::UsernameNotAllowed
    );
}

/// Failure mode: an admin of `KubeCove` hands out access in a cluster that only trusts the
/// sign-in provider.
#[test]
fn registered_clusters_see_only_what_the_provider_said_unless_they_ask() {
    let policy = ImpersonationPolicy {
        groups_prefix: "oidc:".into(),
        default_group: Some("everyone".into()),
        ..ImpersonationPolicy::default()
    };
    let remote = |claims: &UserClaims, user: &UserRecord| {
        policy.evaluate("s", claims, user).identities.unwrap()
    };
    let assigned = user(Some("anna"), &["kubecove:admins"]);
    let both = remote(&claims(&["dev"], None), &assigned);
    let provider = both.remote(false).unwrap();
    assert_eq!(provider.username(), PLACEHOLDER_USERNAME);
    assert_eq!(provider.groups(), ["oidc:dev"]);
    assert_eq!(provider.subject(), "s");
    let full = both.remote(true).unwrap();
    assert_eq!(full.username(), "anna");
    assert_eq!(full.groups(), ["everyone", "kubecove:admins", "oidc:dev"]);

    let nothing_from_the_provider = remote(&claims(&[], None), &assigned);
    assert!(nothing_from_the_provider.remote(false).is_none());

    let claimed = ImpersonationPolicy {
        username_claim: true,
        ..policy
    };
    let both = claimed
        .evaluate("s", &claims(&[], Some("bea")), &assigned)
        .identities
        .unwrap();
    assert_eq!(both.home().username(), "anna");
    assert_eq!(both.remote(false).unwrap().username(), "bea");
}
