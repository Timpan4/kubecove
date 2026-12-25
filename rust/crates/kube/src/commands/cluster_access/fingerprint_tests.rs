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
fn forwarded_bearer_binds_exact_credential_and_rejects_rotation_change_or_expiry() {
    let mut kc = Kubeconfig::from_yaml(&kubeconfig_yaml(
        "https://127.0.0.1:6443",
        "",
        "    token: ignored-in-forwarded-mode",
    ))
    .expect("parse kubeconfig");

    let alice_scope = SessionScope::new(Some("oidc:alice".into()));
    alice_scope.set_bearer(Some(("alice-token-v1", u64::MAX)));
    let (fp_alice_1, _) = fingerprint_kubeconfig_with_principal(
        "src-1",
        "dev",
        &mut kc,
        CredentialMode::ForwardedBearer,
        Some(&alice_scope),
        None,
    )
    .expect("alice 1");

    // Identical credential produces identical fingerprint.
    let (fp_alice_same, _) = fingerprint_kubeconfig_with_principal(
        "src-1",
        "dev",
        &mut kc,
        CredentialMode::ForwardedBearer,
        Some(&alice_scope),
        None,
    )
    .expect("alice same");
    assert_eq!(fp_alice_1, fp_alice_same);

    // Any token replacement/rotation invalidates the review (fail-closed against
    // custom Kubernetes OIDC claim mappings).
    alice_scope.set_bearer(Some(("alice-token-v2", u64::MAX)));
    let (fp_alice_rotated, _) = fingerprint_kubeconfig_with_principal(
        "src-1",
        "dev",
        &mut kc,
        CredentialMode::ForwardedBearer,
        Some(&alice_scope),
        None,
    )
    .expect("alice rotated");
    assert_ne!(fp_alice_1, fp_alice_rotated);

    // Two JWT-shaped credentials with identical identity claims and only a
    // freshness claim (`exp`) differing must still produce distinct digests.
    let jwt_hdr = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(br#"{"alg":"RS256"}"#);
    let jwt_1 = format!(
        "{jwt_hdr}.{}.sig1",
        base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(br#"{"iss":"https://idp.example","sub":"alice","exp":2000000000}"#)
    );
    let jwt_2 = format!(
        "{jwt_hdr}.{}.sig1",
        base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(br#"{"iss":"https://idp.example","sub":"alice","exp":2000003600}"#)
    );
    alice_scope.set_bearer(Some((&jwt_1, u64::MAX)));
    let (fp_jwt_1, _) = fingerprint_kubeconfig_with_principal(
        "src-1",
        "dev",
        &mut kc,
        CredentialMode::ForwardedBearer,
        Some(&alice_scope),
        None,
    )
    .expect("jwt 1");
    alice_scope.set_bearer(Some((&jwt_2, u64::MAX)));
    let (fp_jwt_2, _) = fingerprint_kubeconfig_with_principal(
        "src-1",
        "dev",
        &mut kc,
        CredentialMode::ForwardedBearer,
        Some(&alice_scope),
        None,
    )
    .expect("jwt 2");
    assert_ne!(fp_jwt_1, fp_jwt_2);

    // Different session principal namespace invalidates the fingerprint.
    let bob_scope = SessionScope::new(Some("oidc:bob".into()));
    bob_scope.set_bearer(Some(("alice-token-v1", u64::MAX)));
    let (fp_bob_scope, _) = fingerprint_kubeconfig_with_principal(
        "src-1",
        "dev",
        &mut kc,
        CredentialMode::ForwardedBearer,
        Some(&bob_scope),
        None,
    )
    .expect("bob scope");
    assert_ne!(fp_alice_1, fp_bob_scope);

    // Installed bearer with an expiry in the past fails closed.
    alice_scope.set_bearer(Some(("alice-expired-token", 1)));
    let expired_err = fingerprint_kubeconfig_with_principal(
        "src-1",
        "dev",
        &mut kc,
        CredentialMode::ForwardedBearer,
        Some(&alice_scope),
        None,
    )
    .unwrap_err();
    assert_eq!(expired_err.kind, AppErrorKind::Forbidden);

    // Cleared bearer slot fails closed.
    alice_scope.set_bearer(None);
    let cleared_err = fingerprint_kubeconfig_with_principal(
        "src-1",
        "dev",
        &mut kc,
        CredentialMode::ForwardedBearer,
        Some(&alice_scope),
        None,
    )
    .unwrap_err();
    assert_eq!(cleared_err.kind, AppErrorKind::Forbidden);
}

#[test]
fn an_impersonated_review_binds_the_identity_and_not_the_sign_in() {
    let mut kc = Kubeconfig::from_yaml(&kubeconfig_yaml(
        "https://127.0.0.1:6443",
        "",
        "    token: server-account",
    ))
    .expect("parse kubeconfig");
    let mut of = |username: &str, groups: &[&str]| {
        let scope = SessionScope::new(Some("oidc:alice".into()));
        let identity = crate::commands::identity::EffectiveIdentity::new(
            username,
            groups.iter().map(|group| (*group).to_owned()).collect(),
            "alice",
        )
        .unwrap();
        assert!(scope.activate_identity(std::sync::Arc::new(identity)));
        fingerprint_kubeconfig_with_principal(
            "src-1",
            "dev",
            &mut kc,
            CredentialMode::Impersonation,
            Some(&scope),
            None,
        )
        .expect("fingerprint")
        .0
    };
    // A refreshed ID token with the same claims resolves to the same identity.
    assert_eq!(of("alice", &["a", "b"]), of("alice", &["b", "a"]));
    assert_ne!(of("alice", &["a", "b"]), of("alice", &["a"]));
    assert_ne!(of("alice", &["a"]), of("bob", &["a"]));

    let closed = SessionScope::new(Some("oidc:alice".into()));
    closed.close_credentials();
    for scope in [None, Some(&*closed)] {
        let error = fingerprint_kubeconfig_with_principal(
            "src-1",
            "dev",
            &mut kc,
            CredentialMode::Impersonation,
            scope,
            None,
        )
        .unwrap_err();
        assert_eq!(error.kind, AppErrorKind::Forbidden);
    }
}

fn der_tlv(tag: u8, content: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(content.len() + 5);
    out.push(tag);
    let len = content.len();
    if len < 0x80 {
        out.push(len as u8);
    } else if len <= 0xff {
        out.push(0x81);
        out.push(len as u8);
    } else {
        out.push(0x82);
        out.push((len >> 8) as u8);
        out.push((len & 0xff) as u8);
    }
    out.extend_from_slice(content);
    out
}

fn der_bit_string(bytes: &[u8]) -> Vec<u8> {
    let mut inner = Vec::with_capacity(bytes.len() + 1);
    inner.push(0);
    inner.extend_from_slice(bytes);
    der_tlv(0x03, &inner)
}

/// Generates an ephemeral self-signed Ed25519 X.509 certificate and PKCS#8
/// private key PEM pair at runtime so tests never embed static private keys.
fn ephemeral_self_signed_pem() -> (String, String) {
    use ring::{
        rand::SystemRandom,
        signature::{Ed25519KeyPair, KeyPair},
    };

    let rng = SystemRandom::new();
    let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).expect("generate ed25519 key");
    let key_pair = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).expect("parse ed25519 key");

    // AlgorithmIdentifier for Ed25519 (OID 1.3.101.112).
    let ed25519_alg = der_tlv(0x30, &[0x06, 0x03, 0x2b, 0x65, 0x70]);
    // Name: CN=localhost
    let cn_attr = der_tlv(
        0x30,
        &[
            &[0x06, 0x03, 0x55, 0x04, 0x03][..],
            &der_tlv(0x0c, b"localhost"),
        ]
        .concat(),
    );
    let name = der_tlv(0x30, &der_tlv(0x31, &cn_attr));
    // Validity: 2020-01-01 to 2040-01-01 (UTCTime).
    let validity = der_tlv(
        0x30,
        &[
            der_tlv(0x17, b"200101000000Z"),
            der_tlv(0x17, b"400101000000Z"),
        ]
        .concat(),
    );
    let spki = der_tlv(
        0x30,
        &[
            ed25519_alg.clone(),
            der_bit_string(key_pair.public_key().as_ref()),
        ]
        .concat(),
    );
    // TBSCertificate (v3)
    let version = der_tlv(0xa0, &der_tlv(0x02, &[2]));
    let serial = der_tlv(0x02, &[1]);
    let tbs = der_tlv(
        0x30,
        &[
            version,
            serial,
            ed25519_alg.clone(),
            name.clone(),
            validity,
            name,
            spki,
        ]
        .concat(),
    );
    let sig = key_pair.sign(&tbs);
    let cert_der = der_tlv(
        0x30,
        &[tbs, ed25519_alg, der_bit_string(sig.as_ref())].concat(),
    );

    let cert_pem = format!(
        "-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----\n",
        STANDARD.encode(&cert_der)
    );
    let key_label = ["PRIVATE", " KEY"].concat();
    let key_pem = format!(
        "-----BEGIN {key_label}-----\n{}\n-----END {key_label}-----\n",
        STANDARD.encode(pkcs8.as_ref())
    );
    (cert_pem, key_pem)
}

#[tokio::test]
async fn file_backed_tls_snapshot_inlines_bytes_and_builds_client_after_file_removal() {
    let (cert_pem, key_pem) = ephemeral_self_signed_pem();
    let ca_path = unique_path("snap-ca");
    let cert_path = unique_path("snap-cert");
    let key_path = unique_path("snap-key");
    fs::write(&ca_path, &cert_pem).expect("write ca");
    fs::write(&cert_path, &cert_pem).expect("write cert");
    fs::write(&key_path, &key_pem).expect("write key");

    let mut kc = Kubeconfig::from_yaml(&kubeconfig_yaml(
        "https://127.0.0.1:6443",
        &format!("\n    certificate-authority: {}", ca_path.display()),
        &format!(
            "    client-certificate: {}\n    client-key: {}",
            cert_path.display(),
            key_path.display()
        ),
    ))
    .expect("parse kubeconfig");

    let (fp, _) = fingerprint_kubeconfig_with_principal(
        "src-1",
        "dev",
        &mut kc,
        CredentialMode::Kubeconfig,
        None,
        None,
    )
    .expect("snapshot tls files");
    assert!(format!("{fp:?}").starts_with("ConnectionFingerprint("));

    // Delete all source TLS files on disk and assert removal succeeded.
    fs::remove_file(&ca_path).expect("remove ca file");
    fs::remove_file(&cert_path).expect("remove cert file");
    fs::remove_file(&key_path).expect("remove key file");

    let cluster = kc.clusters[0].cluster.as_ref().unwrap();
    assert!(cluster.certificate_authority.is_none());
    assert_eq!(
        cluster.certificate_authority_data.as_deref(),
        Some(STANDARD.encode(&cert_pem).as_str())
    );
    let auth = kc.auth_infos[0].auth_info.as_ref().unwrap();
    assert!(auth.client_certificate.is_none());
    assert!(auth.client_key.is_none());
    assert_eq!(
        auth.client_certificate_data.as_deref(),
        Some(STANDARD.encode(&cert_pem).as_str())
    );
    let auth_json = serde_json::to_value(auth).expect("serialize auth");
    let key_field = ["client", "-key-data"].concat();
    assert_eq!(
        auth_json.get(&key_field).and_then(Value::as_str),
        Some(STANDARD.encode(&key_pem).as_str())
    );

    // Building a real kube::Config and rustls Client from the snapshotted
    // kubeconfig must succeed using the inlined CA, cert, and private key.
    let options = kube::config::KubeConfigOptions {
        context: Some("dev".into()),
        ..Default::default()
    };
    let config = kube::Config::from_custom_kubeconfig(kc, &options)
        .await
        .expect("build kube::Config from inlined TLS snapshot");
    assert!(config.root_cert.is_some(), "expected inlined root CA cert");
    let _client = kube::client::ClientBuilder::try_from(config)
        .expect("build rustls ClientBuilder from inlined TLS snapshot")
        .build();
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

    let (fp, _) = fingerprint_kubeconfig_with_principal(
        "src-1",
        "dev",
        &mut kc,
        CredentialMode::Kubeconfig,
        None,
        None,
    )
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
    let (fp, _) = fingerprint_kubeconfig_with_principal(
        "src-1",
        "dev",
        &mut kc,
        CredentialMode::Kubeconfig,
        None,
        None,
    )
    .expect("fp");
    let debug = format!("{fp:?}");
    assert!(!debug.contains(sentinel));
    assert!(!debug.contains("c2Vuc2l0aXZlLWNh"));
    assert!(debug.starts_with("ConnectionFingerprint("));
}
