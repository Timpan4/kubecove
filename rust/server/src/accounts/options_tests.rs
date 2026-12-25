// Failure modes (ADR 0056): a switch that silently does nothing on the chosen route, a
// reserved name in operator settings, and a restriction that leaves another door open.
use super::*;

fn oidc() -> OidcConfig {
    OidcConfig::new(
        "https://id.example".into(),
        "client".into(),
        None,
        Duration::from_mins(1),
    )
    .unwrap()
}

fn forwarding() -> OidcConfig {
    oidc()
        .with_forwarded_credentials("kubernetes".into())
        .unwrap()
}

fn options(arguments: &[(&str, &str)]) -> PerUserOptions {
    let mut options = PerUserOptions::default();
    for (flag, value) in arguments {
        match *flag {
            "--kubernetes-impersonation" => options.impersonation = true,
            "--read-only" => options.read_only = true,
            "--registered-clusters" => options.registered_clusters = true,
            flag => options.set(flag, (*value).to_owned()).unwrap(),
        }
    }
    options
}

fn impersonating(arguments: &[(&str, &str)]) -> Result<UsersConfig, String> {
    let base = [
        ("--kubernetes-impersonation", ""),
        ("--users-namespace", "kubecove"),
    ];
    let arguments = [&base, arguments].concat();
    options(&arguments)
        .apply(Some(oidc()), false)
        .map(|(_, users)| users.unwrap())
}

#[test]
fn forwarding_refuses_every_impersonation_setting() {
    for (flag, value) in [
        ("--oidc-groups-prefix", "oidc:"),
        ("--oidc-username-claim", "login"),
        ("--default-group", "kubecove:viewers"),
        ("--impersonation-allowed-group", "dev"),
        ("--impersonation-allowed-user", "anna"),
        ("--registered-clusters", ""),
        ("--read-only", ""),
        ("--read-only-allow", "secrets"),
    ] {
        let error = options(&[("--users-namespace", "kubecove"), (flag, value)])
            .apply(Some(forwarding()), false)
            .err()
            .unwrap();
        assert!(
            error.contains(flag) && error.contains("no effect"),
            "{error}"
        );
        assert!(
            options(&[(flag, value)])
                .apply(Some(oidc()), false)
                .is_err()
        );
    }
    let (_, users) = options(&[("--users-namespace", "kubecove")])
        .apply(Some(forwarding()), false)
        .unwrap();
    assert!(users.unwrap().impersonation.is_none());
    let both = options(&[
        ("--kubernetes-impersonation", ""),
        ("--users-namespace", "kubecove"),
    ]);
    assert!(both.apply(Some(forwarding()), false).is_err());
}

#[test]
fn existing_deployments_need_no_new_settings() {
    assert!(
        PerUserOptions::default()
            .apply(None, true)
            .unwrap()
            .1
            .is_none()
    );
    let (config, users) = PerUserOptions::default()
        .apply(Some(forwarding()), false)
        .unwrap();
    assert!(config.unwrap().forwards_credentials());
    assert!(users.is_none());
}

#[test]
fn impersonation_needs_oidc_users_and_no_mcp() {
    let route = [("--kubernetes-impersonation", "")];
    assert!(options(&route).apply(Some(oidc()), false).is_err());
    let route = [
        ("--kubernetes-impersonation", ""),
        ("--users-namespace", "kubecove"),
    ];
    assert!(options(&route).apply(None, false).is_err());
    assert!(options(&route).apply(Some(oidc()), true).is_err());
    assert!(options(&route).apply(Some(oidc()), false).is_ok());
    // Users without a per-user route would only look like access control.
    assert!(
        options(&[("--users-namespace", "kubecove")])
            .apply(Some(oidc()), false)
            .is_err()
    );
}

#[test]
fn reserved_names_are_refused_in_operator_settings() {
    for (flag, value) in [
        ("--oidc-groups-prefix", "kubecove:"),
        ("--oidc-groups-prefix", "system:"),
        ("--oidc-groups-prefix", " system:"),
        ("--default-group", "system:masters"),
        ("--default-group", ""),
        ("--default-group", " dev"),
        ("--impersonation-allowed-group", "system:masters"),
        ("--impersonation-allowed-user", "system:admin"),
        ("--impersonation-allowed-user", "kubecove:root"),
        ("--auto-create-users", "yes"),
        ("--oidc-groups-claim", " "),
        ("--oidc-scopes", "gro\"ups"),
    ] {
        assert!(impersonating(&[(flag, value)]).is_err(), "{flag} {value:?}");
    }
    let mut short = options(&[
        ("--kubernetes-impersonation", ""),
        ("--users-namespace", "kubecove"),
    ]);
    short.max_staleness = Some(Duration::from_secs(30));
    assert!(short.apply(Some(oidc()), false).is_err());
}

#[test]
fn either_allowlist_restricts_both_kinds_of_name() {
    let allowlist = |arguments: &[(&str, &str)]| {
        impersonating(arguments)
            .unwrap()
            .impersonation
            .unwrap()
            .allowlist
            .unwrap()
    };
    let groups = allowlist(&[("--impersonation-allowed-group", "dev")]);
    assert_eq!(
        groups.users.into_iter().collect::<Vec<_>>(),
        ["kubecove:user"]
    );
    let users = allowlist(&[("--impersonation-allowed-user", "anna")]);
    assert!(users.groups.is_empty());
    assert_eq!(
        users.users.into_iter().collect::<Vec<_>>(),
        ["anna", "kubecove:user"]
    );
    assert!(
        impersonating(&[
            ("--impersonation-allowed-group", "dev"),
            ("--default-group", "everyone"),
        ])
        .is_err(),
        "a default group outside the allowlist would never apply"
    );
}

#[test]
fn read_only_exceptions_are_explicit() {
    let users = impersonating(&[
        ("--read-only", ""),
        ("--read-only-allow", "secrets"),
        ("--read-only-allow", "writes:dev"),
    ])
    .unwrap();
    let check = users.self_check().unwrap();
    let cap = check.read_only.unwrap();
    assert!(cap.secrets && !cap.exec && !cap.user_management);
    assert_eq!(cap.write_namespaces, ["dev"]);
    assert!(impersonating(&[("--read-only-allow", "secrets")]).is_err());
    for invalid in ["writes:", "everything", ""] {
        assert!(impersonating(&[("--read-only", ""), ("--read-only-allow", invalid)]).is_err());
    }
}
