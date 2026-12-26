use super::super::failure::Failure;
use super::*;

const SOURCE: &str = "https://charts.example.test/stable";

/// `charts.example.test` has the index. The chart is at `url`, whatever host that is.
async fn repository(
    names: &[(&'static str, &str)],
    url: &'static str,
    chart: impl Fn(&Seen) -> Reply + Send + Sync + 'static,
) -> Sources {
    let digest = sha256_hex(&chart_archive());
    Sources::new(names, move |seen| {
        if seen.path == "/stable/index.yaml" {
            Reply::Ok(index_of(url, &digest))
        } else {
            chart(seen)
        }
    })
    .await
}

#[tokio::test]
async fn a_chart_is_fetched_only_on_request_and_its_digest_is_verified() {
    let sources = repository(
        &[("charts.example.test", PUBLIC)],
        "demo-1.0.0.tgz?token=signed",
        |_| Reply::Ok(chart_archive()),
    )
    .await;
    let id = sources.approve(SOURCE, true);
    assert!(sources.seen().is_empty(), "approving contacts nothing");

    let fetched = on_server(sources.fetch(&id, "demo", "1.0.0"))
        .await
        .ok()
        .unwrap();
    assert!(fetched.digest_verified);
    assert_eq!(fetched.archive.bytes, chart_archive());
    assert_eq!(
        fetched.origin,
        "https://charts.example.test/stable/demo-1.0.0.tgz"
    );
    assert_eq!(
        sources.sent_to("charts.example.test"),
        [Some(BASIC.to_owned()), Some(BASIC.to_owned())]
    );
}

#[tokio::test]
async fn a_redirect_to_another_origin_gets_no_credentials_and_neither_does_the_way_back() {
    let sources = repository(
        &[
            ("charts.example.test", PUBLIC),
            ("cdn.example.test", PUBLIC),
        ],
        "demo.tgz",
        |seen| match (seen.host.as_str(), seen.path.as_str()) {
            ("charts.example.test", "/stable/demo.tgz") => {
                Reply::redirect("https://cdn.example.test/demo")
            }
            ("cdn.example.test", _) => Reply::redirect("https://charts.example.test/final"),
            _ => Reply::Ok(chart_archive()),
        },
    )
    .await;
    let id = sources.approve(SOURCE, true);
    assert!(sources.fetch(&id, "demo", "1.0.0").await.is_ok());
    assert_eq!(sources.sent_to("cdn.example.test"), [None]);
    assert_eq!(
        sources.sent_to("charts.example.test"),
        [Some(BASIC.to_owned()), Some(BASIC.to_owned()), None]
    );
}

#[tokio::test]
async fn a_chart_on_another_origin_needs_its_own_approval() {
    let sources = repository(
        &[
            ("charts.example.test", PUBLIC),
            ("files.example.test", PUBLIC),
        ],
        "https://files.example.test/demo.tgz",
        |_| Reply::Ok(chart_archive()),
    )
    .await;
    let id = sources.approve(SOURCE, true);
    assert_eq!(
        failure_of(sources.fetch(&id, "demo", "1.0.0").await),
        Failure::NotApproved("https://files.example.test".into())
    );
    assert_eq!(
        sources.sent_to("files.example.test"),
        [] as [std::option::Option<std::string::String>; 0]
    );

    sources.approve("https://files.example.test", false);
    assert!(sources.fetch(&id, "demo", "1.0.0").await.is_ok());
    assert_eq!(sources.sent_to("files.example.test"), [None]);
}

#[tokio::test]
async fn a_server_refuses_private_addresses_also_after_a_redirect() {
    for (private, location) in [
        ("10.0.0.7", "https://inside.example.test/secret"),
        ("169.254.169.254", "https://inside.example.test/secret"),
        ("::ffff:10.0.0.7", "https://inside.example.test/secret"),
        ("fd00::7", "https://inside.example.test/secret"),
        (PUBLIC, "https://127.0.0.1/secret"),
        (PUBLIC, "https://2130706433/secret"),
        (PUBLIC, "https://[::ffff:169.254.169.254]/secret"),
    ] {
        let sources = repository(
            &[
                ("charts.example.test", PUBLIC),
                ("inside.example.test", private),
            ],
            "demo.tgz",
            move |seen| match seen.path.as_str() {
                "/stable/demo.tgz" => Reply::redirect(location),
                _ => Reply::Ok(chart_archive()),
            },
        )
        .await;
        let id = sources.approve(SOURCE, false);
        assert_eq!(
            failure_of(on_server(sources.fetch(&id, "demo", "1.0.0")).await),
            Failure::PrivateAddress,
            "{private} {location}"
        );
        assert!(
            sources.seen().iter().all(|seen| seen.path != "/secret"),
            "no connection to {location}"
        );
    }
}

#[tokio::test]
async fn a_desktop_can_use_a_private_repository() {
    let sources = repository(&[("charts.example.test", "10.0.0.7")], "demo.tgz", |_| {
        Reply::Ok(chart_archive())
    })
    .await;
    let id = sources.approve(SOURCE, false);
    assert!(sources.fetch(&id, "demo", "1.0.0").await.is_ok());
    assert_eq!(
        failure_of(
            on_server(async {
                let source = sources.store.source(&id).unwrap();
                download::versions(&sources.store, &source, "demo").await
            })
            .await
        ),
        Failure::PrivateAddress
    );
}

#[tokio::test]
async fn a_redirect_never_leaves_https_or_runs_forever() {
    for location in [
        "http://charts.example.test/demo.tgz",
        "file:///etc/passwd",
        "https://ci:pw@charts.example.test/demo.tgz",
        "/stable/demo.tgz",
    ] {
        let sources = repository(&[("charts.example.test", PUBLIC)], "demo.tgz", move |_| {
            Reply::redirect(location)
        })
        .await;
        let id = sources.approve(SOURCE, true);
        assert_eq!(
            failure_of(sources.fetch(&id, "demo", "1.0.0").await),
            Failure::Redirected,
            "{location}"
        );
        assert!(sources.seen().len() <= 7);
    }
}

#[tokio::test]
async fn another_archive_than_the_published_one_is_an_error() {
    let sources = repository(&[("charts.example.test", PUBLIC)], "demo.tgz", |_| {
        Reply::Ok(gzip(b"something else"))
    })
    .await;
    let id = sources.approve(SOURCE, false);
    assert_eq!(
        failure_of(sources.fetch(&id, "demo", "1.0.0").await),
        Failure::DigestMismatch
    );
}

#[tokio::test]
async fn an_oversized_index_stops_the_download() {
    let too_large = 24 * 1024 * 1024 + 1;
    for sized in [true, false] {
        let sources = Sources::new(&[("charts.example.test", PUBLIC)], move |_| {
            let body = vec![b'#'; too_large];
            if sized {
                Reply::Ok(body)
            } else {
                Reply::Unsized(body)
            }
        })
        .await;
        let id = sources.approve(SOURCE, false);
        let source = sources.store.source(&id).unwrap();
        assert!(matches!(
            failure_of(download::index(&sources.store, &source).await),
            Failure::TooLarge(_)
        ));
    }
}

#[tokio::test]
async fn no_error_or_debug_output_has_a_credential() {
    let sources = Sources::new(&[("charts.example.test", PUBLIC)], |seen| {
        // A hostile source repeats what it got.
        let echoed = seen.authorization.clone().unwrap_or_default();
        Reply::Head(401, format!("WWW-Authenticate: {echoed}\r\n"))
    })
    .await;
    let request = approval(SOURCE, true);
    let mut texts = vec![format!("{request:?}")];
    let approved = sources.store.approve(request).unwrap();
    assert!(approved.has_credentials);
    texts.push(format!(
        "{approved:?} {}",
        serde_json::to_string(&approved).unwrap()
    ));
    let source = sources.store.source(&approved.id).unwrap();
    texts.push(format!("{:?}", source.authorization));

    let error = search_helm_charts(
        HelmChartSearchRequest {
            source_id: approved.id,
            query: String::new(),
        },
        State::new(&sources.store),
    )
    .await
    .unwrap_err();
    assert_eq!(error.kind, AppErrorKind::Forbidden);
    assert!(std::error::Error::source(&error).is_none());
    texts.push(format!("{error:?} {error}"));
    for text in texts {
        assert!(
            !text.contains(PASSWORD) && !text.contains(&BASIC[6..]),
            "{text}"
        );
    }
}
