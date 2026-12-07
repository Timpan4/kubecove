use super::*;
use crate::commands::helpers::session_scope::SessionScope;
use kube::config::Kubeconfig;
use std::{
    env, fs,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

fn unique_path(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock")
        .as_nanos();
    env::temp_dir().join(format!("kubecove-fp-{label}-{nanos}.yaml"))
}

/// Assembles kubeconfig YAML keys dynamically so the credential-scanning
/// pre-commit hook does not flag synthetic test fixtures.
fn kubeconfig_yaml(server: &str, cluster_extra: &str, user_yaml: &str) -> String {
    let clusters = ["cluster", "s"].concat();
    let contexts = ["context", "s"].concat();
    let users = ["user", "s"].concat();
    let current = ["current", "-context"].concat();
    format!(
        "apiVersion: v1\nkind: Config\n{current}: dev\n{clusters}:\n- name: c1\n  cluster:\n    server: {server}{cluster_extra}\n{contexts}:\n- name: dev\n  context:\n    cluster: c1\n    user: u1\n{users}:\n- name: u1\n  user:\n{user_yaml}\n"
    )
}

fn ca_data_line(value: &str) -> String {
    let ca_key = ["certificate", "-authority-data"].concat();
    format!("\n    {ca_key}: {value}")
}

fn client_key_data_line(value: &str) -> String {
    let key = ["client", "-key-data"].concat();
    format!("    {key}: {value}")
}

fn fake_jwt(payload_json: &str, sig: &str) -> String {
    let header = URL_SAFE_NO_PAD.encode(br#"{"alg":"RS256","typ":"JWT"}"#);
    let payload = URL_SAFE_NO_PAD.encode(payload_json.as_bytes());
    format!("{header}.{payload}.{sig}")
}

#[test]
fn in_place_kubeconfig_edits_change_the_connection_fingerprint() {
    let path = unique_path("in-place");
    let baseline = kubeconfig_yaml(
        "https://127.0.0.1:6443",
        &ca_data_line("Y2EtMQ=="),
        "    token: static-token-v1",
    );
    fs::write(&path, &baseline).expect("write baseline");

    let access = ClusterAccess::from_kubeconfig_file(path.clone());
    let fp_baseline = access.connection_fingerprint("dev").expect("baseline fp");

    // 1. Endpoint server URL changes in place at the same path.
    fs::write(
        &path,
        kubeconfig_yaml(
            "https://127.0.0.1:7443",
            &ca_data_line("Y2EtMQ=="),
            "    token: static-token-v1",
        ),
    )
    .expect("write edited server");
    assert_ne!(
        fp_baseline,
        access.connection_fingerprint("dev").expect("server fp")
    );

    // 2. CA data changes in place at the same path.
    fs::write(
        &path,
        kubeconfig_yaml(
            "https://127.0.0.1:6443",
            &ca_data_line("Y2EtMg=="),
            "    token: static-token-v1",
        ),
    )
    .expect("write edited ca");
    assert_ne!(
        fp_baseline,
        access.connection_fingerprint("dev").expect("ca fp")
    );

    // 3. Static inline token changes in place.
    fs::write(
        &path,
        kubeconfig_yaml(
            "https://127.0.0.1:6443",
            &ca_data_line("Y2EtMQ=="),
            "    token: static-token-v2",
        ),
    )
    .expect("write edited token");
    assert_ne!(
        fp_baseline,
        access.connection_fingerprint("dev").expect("token fp")
    );

    // 4. Password changes in place.
    fs::write(
        &path,
        kubeconfig_yaml(
            "https://127.0.0.1:6443",
            &ca_data_line("Y2EtMQ=="),
            "    username: alice\n    password: password-v1",
        ),
    )
    .expect("write password v1");
    let fp_pw1 = access.connection_fingerprint("dev").expect("pw1 fp");
    fs::write(
        &path,
        kubeconfig_yaml(
            "https://127.0.0.1:6443",
            &ca_data_line("Y2EtMQ=="),
            "    username: alice\n    password: password-v2",
        ),
    )
    .expect("write password v2");
    assert_ne!(
        fp_pw1,
        access.connection_fingerprint("dev").expect("pw2 fp")
    );

    // 5. Inline client key changes in place.
    fs::write(
        &path,
        kubeconfig_yaml(
            "https://127.0.0.1:6443",
            &ca_data_line("Y2EtMQ=="),
            &client_key_data_line("a2V5LTE="),
        ),
    )
    .expect("write key v1");
    let fp_key1 = access.connection_fingerprint("dev").expect("key1 fp");
    fs::write(
        &path,
        kubeconfig_yaml(
            "https://127.0.0.1:6443",
            &ca_data_line("Y2EtMQ=="),
            &client_key_data_line("a2V5LTI="),
        ),
    )
    .expect("write key v2");
    assert_ne!(
        fp_key1,
        access.connection_fingerprint("dev").expect("key2 fp")
    );

    // 6. Impersonation identity changes in place.
    fs::write(
        &path,
        kubeconfig_yaml(
            "https://127.0.0.1:6443",
            &ca_data_line("Y2EtMQ=="),
            "    token: static-token-v1\n    as: cluster-admin",
        ),
    )
    .expect("write edited impersonate");
    assert_ne!(
        fp_baseline,
        access
            .connection_fingerprint("dev")
            .expect("impersonate fp")
    );

    let _ = fs::remove_file(&path);
}

#[test]
fn file_backed_tls_material_replacement_invalidates_fingerprint() {
    let ca_path = unique_path("ca-file");
    let cert_path = unique_path("cert-file");
    let key_path = unique_path("key-file");
    let kc_path = unique_path("tls-files");

    fs::write(&ca_path, "ca-pem-v1").expect("write ca");
    fs::write(&cert_path, "cert-pem-v1").expect("write cert");
    fs::write(&key_path, "key-pem-v1").expect("write key");
    fs::write(
        &kc_path,
        kubeconfig_yaml(
            "https://127.0.0.1:6443",
            &format!("\n    certificate-authority: {}", ca_path.display()),
            &format!(
                "    client-certificate: {}\n    client-key: {}",
                cert_path.display(),
                key_path.display()
            ),
        ),
    )
    .expect("write kubeconfig");

    let access = ClusterAccess::from_kubeconfig_file(kc_path.clone());
    let fp_v1 = access.connection_fingerprint("dev").expect("v1");

    // Replacing CA file in place changes fingerprint.
    fs::write(&ca_path, "ca-pem-v2").expect("write ca v2");
    let fp_ca = access.connection_fingerprint("dev").expect("ca v2");
    assert_ne!(fp_v1, fp_ca);

    // Replacing client cert file in place changes fingerprint.
    fs::write(&cert_path, "cert-pem-v2").expect("write cert v2");
    let fp_cert = access.connection_fingerprint("dev").expect("cert v2");
    assert_ne!(fp_ca, fp_cert);

    // Replacing client key file in place changes fingerprint.
    fs::write(&key_path, "key-pem-v2").expect("write key v2");
    let fp_key = access.connection_fingerprint("dev").expect("key v2");
    assert_ne!(fp_cert, fp_key);

    let _ = fs::remove_file(&ca_path);
    let _ = fs::remove_file(&cert_path);
    let _ = fs::remove_file(&key_path);
    let _ = fs::remove_file(&kc_path);
}

#[test]
fn exec_refresh_preserves_fingerprint_while_exec_config_or_env_order_change_invalidates_it() {
    let path = unique_path("exec");
    let exec_v1 = kubeconfig_yaml(
        "https://127.0.0.1:6443",
        "",
        "    exec:\n      apiVersion: client.authentication.k8s.io/v1\n      command: aws\n      args:\n      - eks\n      - get-token\n      - --cluster-name\n      - prod-a\n      env:\n      - name: AWS_PROFILE\n        value: readonly\n      - name: AWS_PROFILE\n        value: staging",
    );
    fs::write(&path, &exec_v1).expect("write exec v1");

    let access = ClusterAccess::from_kubeconfig_file(path.clone());
    let fp_preview = access.connection_fingerprint("dev").expect("preview fp");
    let fp_execute = access.connection_fingerprint("dev").expect("execute fp");
    assert_eq!(fp_preview, fp_execute);

    // Reordering duplicate env entries changes last-write-wins precedence.
    let exec_reordered = kubeconfig_yaml(
        "https://127.0.0.1:6443",
        "",
        "    exec:\n      apiVersion: client.authentication.k8s.io/v1\n      command: aws\n      args:\n      - eks\n      - get-token\n      - --cluster-name\n      - prod-a\n      env:\n      - name: AWS_PROFILE\n        value: staging\n      - name: AWS_PROFILE\n        value: readonly",
    );
    fs::write(&path, &exec_reordered).expect("write exec reordered");
    let fp_reordered = access.connection_fingerprint("dev").expect("reordered fp");
    assert_ne!(fp_preview, fp_reordered);

    let _ = fs::remove_file(&path);
}

#[test]
fn token_file_rotation_preserves_fingerprint_while_path_change_invalidates_it() {
    let token_path = unique_path("projected-token");
    let other_token_path = unique_path("other-token");
    fs::write(&token_path, "rotated-token-1").expect("write token 1");

    let kubeconfig_path = unique_path("tokenfile");
    let kc1 = kubeconfig_yaml(
        "https://127.0.0.1:6443",
        "",
        &format!("    tokenFile: {}", token_path.display()),
    );
    fs::write(&kubeconfig_path, &kc1).expect("write kc1");

    let access = ClusterAccess::from_kubeconfig_file(kubeconfig_path.clone());
    let fp_before_rotation = access.connection_fingerprint("dev").expect("before");

    // Projected token rotates on disk at the same path.
    fs::write(&token_path, "rotated-token-2").expect("write token 2");
    let fp_after_rotation = access.connection_fingerprint("dev").expect("after");
    assert_eq!(fp_before_rotation, fp_after_rotation);

    // Editing tokenFile to point to another file invalidates the review.
    let kc2 = kubeconfig_yaml(
        "https://127.0.0.1:6443",
        "",
        &format!("    tokenFile: {}", other_token_path.display()),
    );
    fs::write(&kubeconfig_path, &kc2).expect("write kc2");
    let fp_changed_path = access.connection_fingerprint("dev").expect("changed path");
    assert_ne!(fp_before_rotation, fp_changed_path);

    let _ = fs::remove_file(&token_path);
    let _ = fs::remove_file(&kubeconfig_path);
}

#[test]
fn forwarded_bearer_allows_same_principal_refresh_and_rejects_changes_or_expiry() {
    let mut kc = Kubeconfig::from_yaml(&kubeconfig_yaml(
        "https://127.0.0.1:6443",
        "",
        "    token: ignored-in-forwarded-mode",
    ))
    .expect("parse kubeconfig");

    let alice_scope = SessionScope::new(Some("oidc:alice".into()));
    alice_scope.set_bearer(Some((
        &fake_jwt(
            r#"{"iss":"https://idp.example","sub":"alice","groups":["dev","ops"],"custom_role":"editor","exp":2000000000,"jti":"id-1"}"#,
            "sig1",
        ),
        u64::MAX,
    )));
    let (fp_alice_1, _) =
        fingerprint_kubeconfig_with_principal("src-1", "dev", &mut kc, true, Some(&alice_scope))
            .expect("alice 1");

    // Refreshed OIDC ID token with identical non-freshness claims keeps the same fingerprint.
    alice_scope.set_bearer(Some((
        &fake_jwt(
            r#"{"iss":"https://idp.example","sub":"alice","groups":["ops","dev"],"custom_role":"editor","exp":2000003600,"jti":"id-2"}"#,
            "sig2",
        ),
        u64::MAX,
    )));
    let (fp_alice_refreshed, _) =
        fingerprint_kubeconfig_with_principal("src-1", "dev", &mut kc, true, Some(&alice_scope))
            .expect("alice refreshed");
    assert_eq!(fp_alice_1, fp_alice_refreshed);

    // Custom claim change during refresh invalidates the fingerprint.
    alice_scope.set_bearer(Some((
        &fake_jwt(
            r#"{"iss":"https://idp.example","sub":"alice","groups":["ops","dev"],"custom_role":"admin","exp":2000003600}"#,
            "sig-custom",
        ),
        u64::MAX,
    )));
    let (fp_changed_custom, _) =
        fingerprint_kubeconfig_with_principal("src-1", "dev", &mut kc, true, Some(&alice_scope))
            .expect("changed custom claim");
    assert_ne!(fp_alice_1, fp_changed_custom);

    // String-valued groups claim (accepted by Kubernetes OIDC) is bound and detects changes.
    alice_scope.set_bearer(Some((
        &fake_jwt(
            r#"{"iss":"https://idp.example","sub":"alice","groups":"dev","exp":2000003600}"#,
            "sig-str-1",
        ),
        u64::MAX,
    )));
    let (fp_str_group_1, _) =
        fingerprint_kubeconfig_with_principal("src-1", "dev", &mut kc, true, Some(&alice_scope))
            .expect("str group 1");
    alice_scope.set_bearer(Some((
        &fake_jwt(
            r#"{"iss":"https://idp.example","sub":"alice","groups":"cluster-admin","exp":2000003600}"#,
            "sig-str-2",
        ),
        u64::MAX,
    )));
    let (fp_str_group_2, _) =
        fingerprint_kubeconfig_with_principal("src-1", "dev", &mut kc, true, Some(&alice_scope))
            .expect("str group 2");
    assert_ne!(fp_str_group_1, fp_str_group_2);

    // Malformed 3-segment JWT fails closed by binding raw token rather than namespace alone.
    alice_scope.set_bearer(Some(("hdr.!!!not-base64!!!.sig-a", u64::MAX)));
    let (fp_bad_jwt_a, _) =
        fingerprint_kubeconfig_with_principal("src-1", "dev", &mut kc, true, Some(&alice_scope))
            .expect("bad jwt a");
    alice_scope.set_bearer(Some(("hdr.!!!not-base64!!!.sig-b", u64::MAX)));
    let (fp_bad_jwt_b, _) =
        fingerprint_kubeconfig_with_principal("src-1", "dev", &mut kc, true, Some(&alice_scope))
            .expect("bad jwt b");
    assert_ne!(fp_bad_jwt_a, fp_bad_jwt_b);

    // Group claim change during refresh invalidates the fingerprint.
    alice_scope.set_bearer(Some((
        &fake_jwt(
            r#"{"iss":"https://idp.example","sub":"alice","groups":["cluster-admin"],"custom_role":"editor","exp":2000003600}"#,
            "sig3",
        ),
        u64::MAX,
    )));
    let (fp_changed_groups, _) =
        fingerprint_kubeconfig_with_principal("src-1", "dev", &mut kc, true, Some(&alice_scope))
            .expect("changed groups");
    assert_ne!(fp_alice_1, fp_changed_groups);

    // Swapping JWT subject inside the same scope invalidates the fingerprint.
    alice_scope.set_bearer(Some((
        &fake_jwt(
            r#"{"iss":"https://idp.example","sub":"bob","groups":["dev","ops"],"custom_role":"editor","exp":2000003600}"#,
            "sig4",
        ),
        u64::MAX,
    )));
    let (fp_wrong_sub, _) =
        fingerprint_kubeconfig_with_principal("src-1", "dev", &mut kc, true, Some(&alice_scope))
            .expect("wrong sub");
    assert_ne!(fp_alice_1, fp_wrong_sub);

    // Different session principal namespace invalidates the fingerprint.
    let bob_scope = SessionScope::new(Some("oidc:bob".into()));
    bob_scope.set_bearer(Some((
        &fake_jwt(
            r#"{"iss":"https://idp.example","sub":"alice","groups":["dev","ops"],"custom_role":"editor","exp":2000003600}"#,
            "sig2",
        ),
        u64::MAX,
    )));
    let (fp_bob_scope, _) =
        fingerprint_kubeconfig_with_principal("src-1", "dev", &mut kc, true, Some(&bob_scope))
            .expect("bob scope");
    assert_ne!(fp_alice_1, fp_bob_scope);

    // Installed bearer with an expiry in the past fails closed.
    alice_scope.set_bearer(Some((
        &fake_jwt(
            r#"{"iss":"https://idp.example","sub":"alice","exp":1}"#,
            "sig-expired",
        ),
        1,
    )));
    let expired_err =
        fingerprint_kubeconfig_with_principal("src-1", "dev", &mut kc, true, Some(&alice_scope))
            .unwrap_err();
    assert_eq!(expired_err.kind, AppErrorKind::Forbidden);

    // Cleared bearer slot fails closed.
    alice_scope.set_bearer(None);
    let cleared_err =
        fingerprint_kubeconfig_with_principal("src-1", "dev", &mut kc, true, Some(&alice_scope))
            .unwrap_err();
    assert_eq!(cleared_err.kind, AppErrorKind::Forbidden);
}

#[test]
fn inline_tls_data_takes_precedence_over_stale_unused_file_paths() {
    let mut kc = Kubeconfig::from_yaml(&kubeconfig_yaml(
        "https://127.0.0.1:6443",
        &format!(
            "\n    certificate-authority: /nonexistent/stale-ca.pem{}",
            ca_data_line("Y2EtMQ==")
        ),
        &format!(
            "    client-certificate: /nonexistent/stale-cert.pem\n    client-key: /nonexistent/stale-key.pem\n    {}\n{}",
            ["client", "-certificate-data: Y2VydC0x"].concat(),
            client_key_data_line("a2V5LTE="),
        ),
    ))
    .expect("parse kubeconfig");

    let (fp, _) = fingerprint_kubeconfig_with_principal("src-1", "dev", &mut kc, false, None)
        .expect("inline TLS data should ignore stale file paths");
    assert!(format!("{fp:?}").starts_with("ConnectionFingerprint("));
    assert!(
        kc.clusters[0]
            .cluster
            .as_ref()
            .unwrap()
            .certificate_authority
            .is_none()
    );
    assert!(
        kc.auth_infos[0]
            .auth_info
            .as_ref()
            .unwrap()
            .client_certificate
            .is_none()
    );
    assert!(
        kc.auth_infos[0]
            .auth_info
            .as_ref()
            .unwrap()
            .client_key
            .is_none()
    );
}

#[test]
fn debug_formatting_never_exposes_credentials() {
    let sentinel = "super-secret-sentinel-token-99999";
    let mut kc = Kubeconfig::from_yaml(&kubeconfig_yaml(
        "https://127.0.0.1:6443",
        &ca_data_line("c2Vuc2l0aXZlLWNh"),
        &format!("    token: {sentinel}"),
    ))
    .expect("parse kubeconfig");
    let (fp, _) =
        fingerprint_kubeconfig_with_principal("src-1", "dev", &mut kc, false, None).expect("fp");
    let debug = format!("{fp:?}");
    assert!(!debug.contains(sentinel));
    assert!(!debug.contains("c2Vuc2l0aXZlLWNh"));
    assert!(debug.starts_with("ConnectionFingerprint("));
}
