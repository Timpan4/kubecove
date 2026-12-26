use super::super::failure::Failure;
use super::super::registry::Challenge;
use super::*;
use serde_json::json;

const SOURCE: &str = "oci://registry.example.test/charts";
const NAMES: [(&str, &str); 3] = [
    ("registry.example.test", PUBLIC),
    ("auth.example.test", PUBLIC),
    ("cdn.example.test", PUBLIC),
];

fn manifest(digest: &str) -> Vec<u8> {
    json!({"schemaVersion": 2, "layers": [
        {"mediaType": "application/vnd.cncf.helm.chart.provenance.v1.prov", "digest": "sha256:0", "size": 1},
        {"mediaType": "application/vnd.cncf.helm.chart.content.v1.tar+gzip",
            "digest": format!("sha256:{digest}"), "size": chart_archive().len()},
    ]})
    .to_string()
    .into_bytes()
}

/// A registry that wants a token from `realm` and sends blobs from another host. The token service
/// takes anonymous requests only when `open` is set.
async fn registry(realm: &'static str, open: bool, digest: String) -> Sources {
    Sources::new(&NAMES, move |seen| {
        let authorization = seen.authorization.as_deref();
        match (seen.host.as_str(), seen.path.as_str()) {
            ("cdn.example.test", _) => Reply::Ok(chart_archive()),
            (_, path) if path.starts_with("/token") => {
                if open || authorization == Some(BASIC) {
                    Reply::Ok(br#"{"token":"short-lived"}"#.to_vec())
                } else {
                    Reply::Head(401, String::new())
                }
            }
            ("registry.example.test", _) if authorization != Some("Bearer short-lived") => {
                Reply::Head(
                    401,
                    format!(
                        "WWW-Authenticate: Bearer realm=\"{realm}\",service=\"registry\",scope=\"repository:other:push\"\r\n"
                    ),
                )
            }
            (_, "/v2/charts/demo/manifests/1.0.0_build.1") => Reply::Ok(manifest(&digest)),
            (_, path) if path.starts_with("/v2/charts/demo/blobs/sha256:") => {
                Reply::redirect("https://cdn.example.test/blob?signature=x")
            }
            _ => Reply::not_found(),
        }
    })
    .await
}

fn digest() -> String {
    sha256_hex(&chart_archive())
}

#[tokio::test]
async fn a_token_realm_on_another_host_gets_credentials_only_after_its_approval() {
    let sources = registry("https://auth.example.test/token", false, digest()).await;
    let id = sources.approve(SOURCE, true);
    assert_eq!(
        failure_of(sources.fetch(&id, "demo", "1.0.0+build.1").await),
        Failure::SignInElsewhere("https://auth.example.test".into())
    );
    assert_eq!(sources.sent_to("auth.example.test"), [None]);

    sources.approve("https://auth.example.test", false);
    let fetched = sources
        .fetch(&id, "demo", "1.0.0+build.1")
        .await
        .ok()
        .unwrap();
    assert_eq!(fetched.origin, "oci://registry.example.test/charts/demo");
    assert!(fetched.digest_verified);
    assert_eq!(
        sources.sent_to("auth.example.test"),
        [None, Some(BASIC.to_owned())]
    );
    // The blob's host gets neither the credentials nor the token.
    assert_eq!(sources.sent_to("cdn.example.test"), [None]);
}

#[tokio::test]
async fn the_registry_itself_never_gets_the_password_with_a_token_sign_in() {
    let sources = registry("https://registry.example.test/token", false, digest()).await;
    let id = sources.approve(SOURCE, true);
    assert!(sources.fetch(&id, "demo", "1.0.0+build.1").await.is_ok());
    for seen in sources.seen() {
        let is_sign_in = seen.path.starts_with("/token");
        assert_eq!(seen.authorization.as_deref() == Some(BASIC), is_sign_in);
        if is_sign_in {
            // The scope is the chart and not what the registry asked for.
            assert_eq!(
                seen.path,
                "/token?scope=repository%3Acharts%2Fdemo%3Apull&service=registry"
            );
        }
    }
}

#[tokio::test]
async fn a_public_registry_needs_no_credentials() {
    let sources = registry("https://auth.example.test/token", true, digest()).await;
    let id = sources.approve(SOURCE, false);
    assert!(sources.fetch(&id, "demo", "1.0.0+build.1").await.is_ok());
}

#[tokio::test]
async fn another_blob_than_the_manifest_names_is_an_error() {
    let sources = registry(
        "https://auth.example.test/token",
        true,
        sha256_hex(b"other"),
    )
    .await;
    let id = sources.approve(SOURCE, false);
    assert_eq!(
        failure_of(sources.fetch(&id, "demo", "1.0.0+build.1").await),
        Failure::DigestMismatch
    );
}

#[tokio::test]
async fn a_manifest_that_does_not_match_its_own_digest_is_an_error() {
    let sources = Sources::new(&NAMES, |_| {
        Reply::With(
            format!("Docker-Content-Digest: sha256:{}", sha256_hex(b"other")),
            manifest(&digest()),
        )
    })
    .await;
    let id = sources.approve(SOURCE, false);
    assert_eq!(
        failure_of(sources.fetch(&id, "demo", "1.0.0").await),
        Failure::DigestMismatch
    );
}

/// A registry whose first page of tags points to `next`.
async fn tags(next: &'static str) -> Result<Vec<HelmChartVersion>, AppError> {
    let sources = Sources::new(&NAMES, move |seen| {
        if seen.path.contains("last=") {
            return Reply::Ok(br#"{"tags":["1.9.0","1.10.0"]}"#.to_vec());
        }
        Reply::With(
            format!("Link: <{next}>; rel=\"next\""),
            br#"{"tags":["1.9.0","sha256-abc.sig","latest","2.0.0-rc.1","1.0.0_b1"]}"#.to_vec(),
        )
    })
    .await;
    let source_id = sources.approve(SOURCE, true);
    let chart = "demo".into();
    let answer = list_helm_chart_versions(
        HelmChartVersionsRequest { source_id, chart },
        State::new(&sources.store),
    )
    .await;
    assert_eq!(
        sources.sent_to("cdn.example.test"),
        [] as [std::option::Option<std::string::String>; 0]
    );
    answer
}

#[tokio::test]
async fn versions_follow_pages_and_leave_other_tags_out() {
    let versions = tags("/v2/charts/demo/tags/list?last=x&n=1000")
        .await
        .unwrap();
    let versions: Vec<&str> = versions
        .iter()
        .map(|entry| entry.version.as_str())
        .collect();
    assert_eq!(versions, ["2.0.0-rc.1", "1.10.0", "1.9.0", "1.0.0+b1"]);
}

#[tokio::test]
async fn a_tag_list_on_another_host_or_without_an_end_is_refused() {
    for next in [
        "https://cdn.example.test/v2/charts/demo/tags/list?last=x",
        "/v2/charts/demo/tags/list?n=1000",
    ] {
        assert_eq!(tags(next).await.unwrap_err().kind, AppErrorKind::Validation);
    }
}

#[test]
fn challenges_are_read_with_and_without_quotes() {
    assert_eq!(
        Challenge::parse(r#"Bearer realm="https://a.test/t?x=1,2", service=reg,scope="s""#),
        Some(Challenge::Bearer {
            realm: "https://a.test/t?x=1,2".into(),
            service: Some("reg".into()),
        })
    );
    assert_eq!(
        Challenge::parse("Basic realm=\"x\""),
        Some(Challenge::Basic)
    );
    assert_eq!(Challenge::parse("Bearer service=\"x\""), None);
    assert_eq!(Challenge::parse("Bearer realm=\"open"), None);
}
