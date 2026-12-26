use super::super::review::upload_target;
use super::*;

#[tokio::test]
async fn unchanged_names_and_metadata_do_not_authorize_another_object() {
    for (path, identity) in [
        ("/app", (1, 22)),
        ("/app", (2, 2)),
        ("/app/a", (1, 33)),
        ("/app/a", (2, 3)),
    ] {
        let fake = FakeContainer::new(&[("/app/a", FILE, b"old")]);
        let review = review("/app/a", Some(b"new"));
        let (target, _) = upload_target(&fake, &fake.check().await.unwrap(), &review.path)
            .await
            .unwrap();
        fake.with(|state| state.identities.insert(path.into(), identity));
        let refused = upload::check_target(&fake, &review, &target)
            .await
            .unwrap_err();
        let running = ContainerTransferRegistry::default().start("one".into(), &review);
        assert_eq!(kind(&running.finish(Err(refused))), Some(Kind::FileChanged));
    }
}

#[tokio::test]
async fn an_inode_swap_after_revalidation_stops_the_remote_move() {
    for replace in [false, true] {
        let fake = FakeContainer::new(&[("/app", DIRECTORY, b"")]);
        fake.with(|state| {
            if replace {
                state.files.insert("/app/a".into(), (FILE, b"old".to_vec()));
            }
            state.changes.insert(
                "find",
                Box::new(move |state| {
                    let path = if replace {
                        state.files.insert("/app/a".into(), (FILE, b"new".to_vec()));
                        "/app/a"
                    } else {
                        "/app"
                    };
                    state.identities.insert(path.into(), (1, 99));
                }),
            );
        });
        let result = send(&fake, "/app/a", b"mine", b"mine").await;
        assert_eq!(kind(&result), Some(Kind::FileChanged));
        assert_eq!(fake.ran("mv"), 0);
        fake.with(|state| {
            if replace {
                assert_eq!(state.files["/app/a"].1, b"new");
            } else {
                assert!(!state.files.contains_key("/app/a"));
            }
        });
    }
}

#[tokio::test]
async fn missing_find_never_falls_back_to_an_unconditional_move() {
    let fake = FakeContainer::new(&[("/app/a", FILE, b"old")]);
    fake.with(|state| state.missing.insert("find"));
    let sent = send(&fake, "/app/a", b"mine", b"mine").await;
    assert_eq!(sent.state, ContainerTransferState::Failed);
    assert_eq!(fake.ran("mv"), 0);
    fake.with(|state| assert_eq!(state.files["/app/a"].1, b"old"));
}

#[tokio::test]
async fn a_link_cannot_redirect_a_new_file_before_copy_or_commit() {
    for before_copy in [true, false] {
        let fake = FakeContainer::new(&[
            ("/link", LINK, b"/app"),
            ("/app", DIRECTORY, b""),
            ("/node", DIRECTORY, b""),
        ]);
        fake.with(|state| {
            state.pod = serde_json::from_value(json!({"spec":{
                "containers":[{"name":"app","volumeMounts":[{"name":"host","mountPath":"/node"}]}],
                "volumes":[{"name":"host","hostPath":{"path":"/srv"}}]
            }}))
            .unwrap();
        });
        let review = review("/link/a", Some(b"new"));
        let (target, _) = upload_target(&fake, &fake.check().await.unwrap(), &review.path)
            .await
            .unwrap();
        let running = ContainerTransferRegistry::default().start("one".into(), &review);
        let redirect =
            |state: &mut fake::State| state.files.get_mut("/link").unwrap().1 = b"/node".to_vec();
        let result = if before_copy {
            fake.with(redirect);
            let refused = upload::check_target(&fake, &review, &target).await;
            Err(refused.unwrap_err())
        } else {
            fake.with(|state| state.changes.insert("sha256sum", Box::new(redirect)));
            upload::copy(
                &fake,
                &review,
                &target,
                stream::iter([Ok(b"new".to_vec())]),
                &running,
            )
            .await
        };
        assert_eq!(kind(&running.finish(result)), Some(Kind::FileChanged));
        assert_eq!(fake.ran("mv"), 0);
        assert_eq!(fake.paths(), ["/app", "/link", "/node"]);
    }
}

#[tokio::test]
async fn the_same_directory_on_another_volume_needs_a_new_review() {
    let fake = FakeContainer::new(&[("/data", DIRECTORY, b"")]);
    let review = review("/data/a", Some(b"new"));
    let (target, _) = upload_target(&fake, &reviews::pod(), &review.path)
        .await
        .unwrap();
    let mut pod = reviews::pod();
    pod.spec.as_mut().unwrap().containers[0]
        .volume_mounts
        .as_mut()
        .unwrap()
        .iter_mut()
        .find(|mount| mount.mount_path == "/data")
        .unwrap()
        .name = "scratch".into();
    fake.with(|state| state.pod = pod);
    let refused = upload::check_target(&fake, &review, &target).await;
    let running = ContainerTransferRegistry::default().start("one".into(), &review);
    assert_eq!(
        kind(&running.finish(Err(refused.unwrap_err()))),
        Some(Kind::FileChanged)
    );
}

#[tokio::test]
async fn a_directory_appearing_at_commit_never_receives_the_partial_file() {
    for replace in [true, false] {
        let fake = FakeContainer::new(&[]);
        fake.with(|state| {
            if replace {
                state.files.insert("/app/a".into(), (FILE, b"old".to_vec()));
            }
            state.changes.insert(
                "find",
                Box::new(|state| {
                    state.files.insert("/app/a".into(), (DIRECTORY, Vec::new()));
                }),
            );
        });
        let sent = send(&fake, "/app/a", b"mine", b"mine").await;
        assert_eq!(sent.state, ContainerTransferState::Failed);
        assert_eq!(fake.ran("mv"), usize::from(!replace));
        fake.with(|state| {
            assert!(
                state
                    .log
                    .iter()
                    .any(|args| args[0] == "find" && args[11] == "-T")
            );
            assert_eq!(state.files["/app/a"].0, DIRECTORY);
        });
        assert_eq!(fake.paths(), ["/app/a"]);
    }
}

#[tokio::test]
async fn an_unsupported_exact_move_is_never_retried() {
    let fake = FakeContainer::new(&[("/app/a", FILE, b"old")]);
    fake.with(|state| state.lacks_mv_t = true);
    let sent = send(&fake, "/app/a", b"mine", b"mine").await;
    assert_eq!(sent.state, ContainerTransferState::Failed);
    assert_eq!(fake.ran("mv"), 1);
    assert_eq!(fake.paths(), ["/app/a"]);
    fake.with(|state| assert_eq!(state.files["/app/a"].1, b"old"));
}
