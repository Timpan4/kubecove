// Failure modes (ADR 0049): a path that leaves its argument; a file name that forges a listing row;
// a followed link; a partial or wrong copy that reaches its destination; a partial file that stays
// after a cancel or a disconnect; a lost answer that reads as a failure; a write into another Pod.
mod fake;
mod requests;
mod responses;
mod reviews;
mod secrets;
mod upload_target;

use super::archive::{ArchiveCheck, file_header, trailer};
use super::exec::{ContainerExec, Exit, PodContainer, command, exit};
use super::listing::{FileStat, list, stat};
use super::local::{LocalDestination, describe};
use super::path::normalize;
use super::transfer::{ContainerTransferRegistry, Stop, result};
use super::{download, upload};
use crate::models::{
    AppError, AppErrorKind, ContainerFileKind, ContainerFileTarget, ContainerTransfer,
    ContainerTransferDirection, ContainerTransferFailureKind as Kind, ContainerTransferReview,
    ContainerTransferState, MAX_CONTAINER_TRANSFER_BYTES,
};
use fake::{DIRECTORY, FILE, FakeContainer, Fault, LINK, failure, sha256, success};
use futures_util::stream;
use http::{Request, Response};
use kube::client::{Body, Client};
use serde_json::json;
use std::{
    fs,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

fn target() -> ContainerFileTarget {
    ContainerFileTarget {
        cluster_context: "dev".into(),
        namespace: "payments".into(),
        pod_name: "api".into(),
        pod_uid: "one".into(),
        container: "app".into(),
    }
}

fn review(path: &str, bytes: Option<&[u8]>) -> ContainerTransferReview {
    ContainerTransferReview {
        review_id: None,
        target: target(),
        direction: if bytes.is_some() {
            ContainerTransferDirection::Upload
        } else {
            ContainerTransferDirection::Download
        },
        path: path.into(),
        archive: false,
        file_name: "file".into(),
        size: bytes.map(|bytes| bytes.len() as u64),
        sha256: bytes.map(sha256),
        existing: None,
        overwrite: false,
        max_bytes: MAX_CONTAINER_TRANSFER_BYTES,
        effect: String::new(),
        warnings: Vec::new(),
    }
}

/// A new directory that the test removes with [`fs::remove_dir_all`].
fn directory() -> PathBuf {
    let path = std::env::temp_dir().join(format!("kubecove-files-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&path).unwrap();
    path
}

async fn save(
    fake: &FakeContainer,
    review: &ContainerTransferReview,
    destination: PathBuf,
) -> ContainerTransfer {
    let running = ContainerTransferRegistry::default().start("one".into(), review);
    let sink = LocalDestination::create(destination).unwrap();
    super::deliver(std::future::ready(Ok(fake.clone())), review, running, sink).await
}

fn app_target(existing: Option<FileStat>) -> super::review::UploadTarget {
    super::review::UploadTarget {
        directory: "/app".into(),
        directory_id: (1, 2),
        mount: None,
        existing,
    }
}

/// Uploads `bytes` in small chunks, as the review of `reviewed` allows.
async fn send(
    fake: &FakeContainer,
    path: &str,
    reviewed: &[u8],
    bytes: &[u8],
) -> ContainerTransfer {
    let review = review(path, Some(reviewed));
    let existing = stat(fake, path).await.unwrap();
    let running = ContainerTransferRegistry::default().start("one".into(), &review);
    let chunks: Vec<_> = bytes.chunks(700).map(|chunk| Ok(chunk.to_vec())).collect();
    let sent = upload::copy(
        fake,
        &review,
        &app_target(existing),
        stream::iter(chunks),
        &running,
    )
    .await;
    running.finish(sent)
}

fn message(transfer: &ContainerTransfer) -> &str {
    transfer
        .failure
        .as_ref()
        .map_or("", |failure| &failure.message)
}

fn kind(transfer: &ContainerTransfer) -> Option<Kind> {
    transfer.failure.as_ref().map(|failure| failure.kind)
}

#[test]
fn a_path_is_absolute_and_never_leaves_its_directory() {
    for (path, expected) in [
        ("/", Some("/")),
        ("/app//logs/./today/", Some("/app/logs/today")),
        ("/-rf", Some("/-rf")),
        ("/a..b/...", Some("/a..b/...")),
        ("app", None),
        ("--help", None),
        ("", None),
        ("/app/../etc/shadow", None),
        ("/app/..", None),
        ("/app/\0", None),
        ("/app\n/etc", None),
    ] {
        assert_eq!(normalize(path).ok().as_deref(), expected, "{path:?}");
    }
}

#[test]
fn a_missing_program_is_told_from_a_failed_and_a_lost_one() {
    for (status, expected) in [
        (Some(success()), Exit::Success),
        (Some(failure("exit", Some(1))), Exit::Failed(Some(1))),
        (Some(failure("exit", Some(127))), Exit::Missing),
        (
            Some(failure(
                "exec: \"ls\": executable file not found in $PATH: unknown",
                None,
            )),
            Exit::Missing,
        ),
        (None, Exit::Lost),
    ] {
        assert_eq!(exit(status.as_ref()), expected);
    }
}

#[tokio::test]
async fn a_listing_shows_links_as_links_and_ignores_forged_names() {
    let forged = "/app/x\n41ed 0 1700000000 fake";
    let fake = FakeContainer::new(&[
        ("/app", DIRECTORY, b""),
        ("/app/config", DIRECTORY, b""),
        ("/app/current.log", LINK, b""),
        ("/app/server.log", FILE, b"12345"),
        (forged, FILE, b""),
    ]);
    let listing = list(&fake, "/app".into()).await.unwrap();
    let rows: Vec<_> = listing
        .entries
        .iter()
        .map(|entry| (entry.name.as_str(), entry.kind, entry.size))
        .collect();
    assert_eq!(
        rows,
        [
            ("config", ContainerFileKind::Directory, None),
            ("current.log", ContainerFileKind::Symlink, None),
            ("server.log", ContainerFileKind::File, Some(5)),
            (
                "x\n41ed 0 1700000000 fake",
                ContainerFileKind::File,
                Some(0)
            ),
        ]
    );
}

#[tokio::test]
async fn a_container_without_find_lists_names_and_one_without_ls_names_the_way_out() {
    let fake = FakeContainer::new(&[
        ("/app", DIRECTORY, b""),
        ("/app/config", DIRECTORY, b""),
        ("/app/run", FILE, b""),
    ]);
    fake.with(|state| state.missing.insert("find"));
    let listing = list(&fake, "/app".into()).await.unwrap();
    assert!(listing.note.is_some());
    assert_eq!(listing.entries[0].kind, ContainerFileKind::Directory);
    assert_eq!(listing.entries[1].kind, ContainerFileKind::Unknown);

    fake.with(|state| state.missing.insert("ls"));
    let error = list(&fake, "/app".into()).await.unwrap_err();
    assert_eq!(error.kind, AppErrorKind::UnsupportedOperation);
    assert_eq!(
        error.message,
        "Container app has no ls. Use a debug container to reach its files."
    );
}

#[tokio::test]
async fn a_download_replaces_its_destination_only_when_the_checksum_matches() {
    let local = directory();
    let destination = local.join("server.log");
    fs::write(&destination, "old").unwrap();
    let fake = FakeContainer::new(&[("/app/server.log", FILE, b"new log")]);
    let review = review("/app/server.log", None);

    fake.with(|state| state.output = Some(b"bad log".to_vec()));
    let failed = save(&fake, &review, destination.clone()).await;
    assert_eq!(kind(&failed), Some(Kind::ChecksumMismatch));
    assert_eq!(
        message(&failed),
        "The copy does not match the file in the container. It was not saved."
    );
    assert_eq!(fs::read(&destination).unwrap(), b"old");
    assert_eq!(fs::read_dir(&local).unwrap().count(), 1);

    let saved = save(&fake, &review, destination.clone()).await;
    assert_eq!(saved.state, ContainerTransferState::Completed);
    assert!(saved.verification.unwrap().verified);
    assert_eq!(saved.sha256, Some(sha256(b"new log")));
    assert_eq!(fs::read(&destination).unwrap(), b"new log");

    fake.with(|state| state.missing.insert("sha256sum"));
    let unverified = save(&fake, &review, destination).await;
    let verification = unverified.verification.unwrap();
    assert!(!verification.verified);
    assert_eq!(
        verification.message,
        "Not verified: the container has no sha256sum. The size matches."
    );
    fs::remove_dir_all(local).unwrap();
}

#[tokio::test]
async fn a_download_stops_for_a_link_a_lost_connection_and_the_limit() {
    let local = directory();
    let mut review = review("/app/server.log", None);
    let fake = FakeContainer::new(&[("/app/server.log", LINK, b"log")]);
    let linked = save(&fake, &review, local.join("a")).await;
    assert_eq!(kind(&linked), Some(Kind::FileChanged));
    assert_eq!(fake.ran("cat"), 0);

    fake.with(|state| {
        state
            .files
            .insert("/app/server.log".into(), (FILE, b"log".to_vec()));
        state.faults.insert("cat", Fault::Lost);
    });
    let lost = save(&fake, &review, local.join("a")).await;
    assert_eq!(
        message(&lost),
        "The connection to the container ended during the copy. It was not saved."
    );

    fake.with(|state| {
        state.faults.clear();
        state.output = Some(vec![0; 11]);
    });
    review.max_bytes = 10;
    let endless = save(&fake, &review, local.join("a")).await;
    assert_eq!(kind(&endless), Some(Kind::TooLarge));
    assert_eq!(fs::read_dir(&local).unwrap().count(), 0);
    fs::remove_dir_all(local).unwrap();
}

#[cfg(unix)]
#[test]
fn a_local_destination_never_follows_a_link_and_leaves_no_partial_file() {
    let local = directory();
    let victim = local.join("victim");
    fs::write(&victim, "keep").unwrap();
    std::os::unix::fs::symlink(&victim, local.join("link")).unwrap();
    assert!(LocalDestination::create(local.join("link")).is_err());
    assert!(LocalDestination::create(PathBuf::from("relative")).is_err());

    let mut dropped = LocalDestination::create(local.join("new")).unwrap();
    dropped.write(b"half").unwrap();
    assert_eq!(fs::read_dir(&local).unwrap().count(), 3);
    drop(dropped);
    assert_eq!(fs::read_dir(&local).unwrap().count(), 2);
    assert_eq!(fs::read(&victim).unwrap(), b"keep");

    let source = describe(&victim).unwrap();
    assert_eq!((source.size, source.sha256), (4, sha256(b"keep")));
    assert!(describe(&local).is_err());
    fs::remove_dir_all(local).unwrap();
}

fn entry(name: &[u8], kind: u8, link: &[u8], data: &[u8]) -> Vec<u8> {
    let mut header = file_header("", data.len() as u64, 0o644, 0);
    header[..name.len()].copy_from_slice(name);
    header[156] = kind;
    header[157..157 + link.len()].copy_from_slice(link);
    header[148..156].fill(b' ');
    let sum: u32 = header.iter().map(|byte| u32::from(*byte)).sum();
    header[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
    let mut entry = header.to_vec();
    entry.extend_from_slice(data);
    entry.resize(entry.len().next_multiple_of(512), 0);
    entry
}

#[test]
fn an_archive_check_counts_hostile_entries_and_notices_a_cut() {
    let check = |entries: &[Vec<u8>], end: bool| {
        let mut bytes = entries.concat();
        if end {
            bytes.extend(trailer(0));
        }
        let mut whole = ArchiveCheck::default();
        whole.update(&bytes);
        let mut split = ArchiveCheck::default();
        bytes.chunks(77).for_each(|chunk| split.update(chunk));
        assert_eq!(whole.finish(), split.finish());
        whole.finish()
    };
    let good = entry(b"config/a", b'0', b"", b"data");
    assert_eq!(check(std::slice::from_ref(&good), true), Some(0));
    assert_eq!(check(std::slice::from_ref(&good), false), None);
    for hostile in [
        vec![entry(b"../../.bashrc", b'0', b"", b"x")],
        vec![entry(b"/etc/passwd", b'0', b"", b"x")],
        vec![entry(b"..\\evil", b'0', b"", b"x")],
        vec![entry(b"config/l", b'2', b"/etc", b"")],
        vec![entry(b"config/l", b'2', b"../../x", b"")],
        vec![
            entry(b"././@LongLink", b'L', b"", b"../long\0"),
            good.clone(),
        ],
        vec![
            entry(b"pax", b'x', b"", b"19 path=../../evil\n"),
            good.clone(),
        ],
        // A tool that takes the size from the record reads the contents as the next entry.
        vec![
            entry(b"pax", b'x', b"", b"10 size=0\n"),
            entry(
                b"config/a",
                b'0',
                b"",
                &entry(b"../../.bashrc", b'0', b"", b"x"),
            ),
        ],
    ] {
        let entries = [vec![good.clone()], hostile, vec![good.clone()]].concat();
        assert_eq!(check(&entries, true), Some(1));
    }
    let mut damaged = good;
    damaged[0] ^= 1;
    assert_eq!(check(&[damaged], true), None);
}

#[tokio::test]
async fn a_directory_download_warns_about_paths_that_leave_it() {
    let local = directory();
    let fake = FakeContainer::new(&[("/app/config", DIRECTORY, b"")]);
    let mut review = review("/app/config", None);
    review.archive = true;
    let mut bytes = entry(b"../../evil", b'0', b"", b"x");
    let cut = bytes.clone();
    bytes.extend(trailer(0));
    fake.with(|state| state.output = Some(bytes.clone()));
    let saved = save(&fake, &review, local.join("config.tar")).await;
    assert_eq!(saved.state, ContainerTransferState::Completed);
    assert_eq!(saved.warnings.len(), 1);
    assert!(!saved.verification.unwrap().verified);
    // The archive itself is saved as it came. Nothing is unpacked.
    assert_eq!(fs::read(local.join("config.tar")).unwrap(), bytes);
    assert_eq!(fs::read_dir(&local).unwrap().count(), 1);

    fake.with(|state| state.output = Some(cut));
    let failed = save(&fake, &review, local.join("cut.tar")).await;
    assert_eq!(kind(&failed), Some(Kind::Container));
    assert!(!local.join("cut.tar").exists());
    fs::remove_dir_all(local).unwrap();
}

#[tokio::test]
async fn an_upload_arrives_whole_with_the_old_mode_and_leaves_no_partial_file() {
    let bytes = vec![7; 200_000];
    let fake = FakeContainer::new(&[("/app/run.sh", 0o100_755, b"old")]);
    let sent = send(&fake, "/app/run.sh", &bytes, &bytes).await;
    assert_eq!(sent.state, ContainerTransferState::Completed, "{sent:?}");
    assert!(sent.verification.unwrap().verified);
    assert_eq!(sent.transferred_bytes, 200_000);
    assert_eq!(fake.paths(), ["/app/run.sh"]);
    fake.with(|state| assert_eq!(state.files["/app/run.sh"], (0o100_755, bytes)));
    fake.with(|state| {
        for command in &state.log {
            assert!(!matches!(command[0].as_str(), "sh" | "bash"), "{command:?}");
        }
    });
}

#[tokio::test]
async fn an_upload_that_fails_changes_nothing_and_removes_its_partial_file() {
    type Setup = fn(&mut fake::State);
    let old = (FILE, b"old".to_vec());
    let grown = (FILE, b"grown".to_vec());
    let cases: [(Setup, &[u8], Kind, &str); 5] = [
        (
            |_| {},
            b"longer than reviewed",
            Kind::FileChanged,
            "The picked file changed since the review. The partial file was removed, and nothing was replaced.",
        ),
        (
            |_| {},
            b"new file!",
            Kind::FileChanged,
            "The picked file changed since the review. The partial file was removed, and nothing was replaced.",
        ),
        (
            |state| {
                state.missing.insert("tar");
            },
            b"new bytes",
            Kind::HelperMissing,
            "Container app has no tar. Use a debug container to reach its files. The partial file was removed, and /app/a did not change.",
        ),
        (
            |state| {
                state.changes.insert(
                    "sha256sum",
                    Box::new(|state: &mut fake::State| {
                        for (path, file) in &mut state.files {
                            if path.contains(".kubecove-") {
                                file.1[0] ^= 1;
                            }
                        }
                    }),
                );
            },
            b"new bytes",
            Kind::ChecksumMismatch,
            "The bytes that arrived do not match the picked file. The partial file was removed, and /app/a did not change.",
        ),
        (
            |state| {
                state.changes.insert(
                    "sha256sum",
                    Box::new(|state: &mut fake::State| {
                        state
                            .files
                            .insert("/app/a".into(), (FILE, b"grown".to_vec()));
                    }),
                );
            },
            b"new bytes",
            Kind::FileChanged,
            "/app/a changed since the review. The partial file was removed, and nothing was replaced.",
        ),
    ];
    for (index, (setup, bytes, expected, text)) in cases.into_iter().enumerate() {
        let fake = FakeContainer::new(&[("/app/a", FILE, b"old")]);
        fake.with(setup);
        let sent = send(&fake, "/app/a", b"new bytes", bytes).await;
        assert_eq!((kind(&sent), message(&sent)), (Some(expected), text));
        assert_eq!(fake.paths(), ["/app/a"]);
        assert_eq!(fake.ran("mv"), 0);
        let left = if index == 4 { &grown } else { &old };
        fake.with(|state| assert_eq!(&state.files["/app/a"], left));
    }
}

#[tokio::test]
async fn an_upload_stops_when_a_link_leads_its_directory_below_proc() {
    let fake = FakeContainer::new(&[
        ("/app/data/a", FILE, b"old"),
        ("/proc/1/root/srv/a", FILE, b"old"),
    ]);
    let review = review("/app/data/a", Some(b"new"));
    let existing = stat(&fake, "/app/data/a").await.unwrap();
    let (target, _) =
        super::review::upload_target(&fake, &fake.check().await.unwrap(), &review.path)
            .await
            .unwrap();
    assert!(upload::check_target(&fake, &review, &target).await.is_ok());
    fake.with(|state| {
        state.files.remove("/app/data/a");
        let link = (LINK, b"/proc/1/root/srv".to_vec());
        state.files.insert("/app/data".into(), link);
    });
    // The file there looks the same.
    assert_eq!(stat(&fake, "/app/data/a").await.unwrap(), existing);
    let running = ContainerTransferRegistry::default().start("one".into(), &review);
    let refused = upload::check_target(&fake, &review, &target).await;
    let ended = running.finish(Err(refused.unwrap_err()));
    assert_eq!(kind(&ended), Some(Kind::FileChanged));
    assert_eq!(
        message(&ended),
        "Nothing can be uploaded to /app/data. KubeCove writes no files below /proc."
    );
}

#[tokio::test]
async fn a_new_file_never_replaces_one_that_appeared_meanwhile() {
    let fake = FakeContainer::new(&[]);
    fake.with(|state| {
        state.changes.insert(
            "find",
            Box::new(|state: &mut fake::State| {
                state
                    .files
                    .insert("/app/a".into(), (FILE, b"theirs".to_vec()));
            }),
        );
    });
    let sent = send(&fake, "/app/a", b"mine", b"mine").await;
    assert_eq!(kind(&sent), Some(Kind::FileChanged));
    assert_eq!(fake.paths(), ["/app/a"]);
    fake.with(|state| assert_eq!(state.files["/app/a"].1, b"theirs"));
}

#[tokio::test]
async fn a_lost_answer_to_the_last_step_is_unconfirmed_and_not_repeated() {
    let fake = FakeContainer::new(&[]);
    fake.with(|state| state.faults.insert("find", Fault::Lost));
    let sent = send(&fake, "/app/a", b"mine", b"mine").await;
    assert_eq!(sent.state, ContainerTransferState::Unconfirmed);
    assert_eq!(fake.ran("mv"), 1);
    assert_eq!(fake.ran("rm"), 0);

    // A replaced Pod is refused before the command, so nothing can have happened.
    let fake = FakeContainer::new(&[]);
    fake.with(|state| {
        state.changes.insert(
            "find",
            Box::new(|state: &mut fake::State| state.replaced = true),
        );
    });
    let refused = send(&fake, "/app/a", b"mine", b"mine").await;
    assert_eq!(kind(&refused), Some(Kind::TargetChanged));
    assert!(message(&refused).contains("a partial file can be left in /app."));
    assert_eq!(fake.ran("mv"), 0);
}

#[tokio::test]
async fn a_cancelled_or_abandoned_upload_removes_its_partial_file() {
    let fake = FakeContainer::new(&[]);
    let review = review("/app/a", Some(&[1; 2000]));
    let registry = ContainerTransferRegistry::default();
    let running = registry.start("one".into(), &review);
    // One chunk arrives, then the client stops sending.
    let source = futures_util::StreamExt::chain(
        stream::iter([Ok::<_, AppError>(vec![1; 1000])]),
        stream::pending(),
    );
    let task = tokio::spawn({
        let fake = fake.clone();
        async move {
            let sent = upload::copy(&fake, &review, &app_target(None), source, &running).await;
            running.finish(sent)
        }
    });
    while fake.paths().is_empty() || registry.get("one").unwrap().transferred_bytes == 0 {
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    assert!(registry.cancel("one"));
    let cancelled = task.await.unwrap();
    assert_eq!(cancelled.state, ContainerTransferState::Cancelled);
    assert_eq!(cancelled.warnings, [] as [std::string::String; 0]);
    assert_eq!(fake.paths(), [] as [std::string::String; 0]);
    assert_eq!(fake.ran("mv"), 0);
    assert!(!registry.cancel("one"));
}

/// Meets a cancel, and then the end of the session, while it puts the local file in place.
struct CancelledWhileSaving {
    registry: ContainerTransferRegistry,
    saved: Arc<AtomicBool>,
}

impl download::Sink for CancelledWhileSaving {
    fn write(&mut self, _: &[u8]) -> impl Future<Output = Result<(), Stop>> + Send {
        std::future::ready(Ok(()))
    }

    async fn finish(self) -> Result<(), Stop> {
        assert!(!self.registry.cancel("one"));
        self.registry.stop_all();
        tokio::task::yield_now().await;
        self.saved.store(true, Ordering::SeqCst);
        Ok(())
    }
}

#[tokio::test]
async fn a_download_that_is_being_saved_can_no_longer_be_cancelled() {
    let fake = FakeContainer::new(&[("/app/a", FILE, b"new")]);
    let review = review("/app/a", None);
    let registry = ContainerTransferRegistry::default();
    let saved = Arc::new(AtomicBool::new(false));
    let sink = CancelledWhileSaving {
        registry: registry.clone(),
        saved: Arc::clone(&saved),
    };
    let running = registry.start("one".into(), &review);
    let container = std::future::ready(Ok(fake));
    let ended = super::deliver(container, &review, running, sink).await;
    assert_eq!(ended.state, ContainerTransferState::Completed);
    assert!(saved.load(Ordering::SeqCst));
}

#[tokio::test]
async fn a_dropped_transfer_is_listed_as_cancelled_and_a_committed_one_cannot_be() {
    let registry = ContainerTransferRegistry::default();
    let review = review("/app/a", None);
    let running = registry.start("one".into(), &review);
    assert!(running.commit());
    assert!(!registry.cancel("one"));
    drop(running);
    let dropped = registry.get("one").unwrap();
    assert_eq!(dropped.state, ContainerTransferState::Cancelled);
    assert_eq!(result(&dropped).unwrap_err().kind, AppErrorKind::Cancelled);

    let running = registry.start("two".into(), &review);
    registry.stop_all();
    running.cancelled().await;
    assert!(!running.commit());
    let _others: Vec<_> = ["a", "b", "c"]
        .map(|id| registry.start(id.into(), &review))
        .into_iter()
        .collect();
    assert!(registry.ensure_room().is_err());
}

#[tokio::test]
async fn no_command_reaches_a_replaced_pod_or_a_restarted_container() {
    let pod = |uid: &str, run: &str| {
        json!({"metadata": {"name": "api", "uid": uid}, "status": {"containerStatuses": [{
            "name": "app", "containerID": run, "image": "", "imageID": "", "ready": true,
            "restartCount": 0, "state": {"running": {}}
        }]}})
    };
    for (live, expected) in [
        (pod("two", "run-1"), "The Pod was replaced."),
        (
            pod("one", "run-2"),
            "Container app restarted since the review.",
        ),
    ] {
        let (service, mut requests) = tower_test::mock::pair::<Request<Body>, Response<Body>>();
        let client = Client::new(service, "default");
        let container = PodContainer::new(client, target(), Some("run-1".into()));
        let server = async {
            let (_, reply) = requests.next_request().await.unwrap();
            let list = json!({"metadata": {}, "items": [live]}).to_string();
            reply.send_response(Response::new(Body::from(list.into_bytes())));
        };
        let (started, ()) = tokio::join!(
            container.start(command(&["cat", "--", "/a"]), false),
            server
        );
        let error = started.err().unwrap();
        assert_eq!(error.kind, AppErrorKind::LiveSessionTargetUnavailable);
        assert_eq!(error.message, expected);
        drop(container);
        assert!(requests.next_request().await.is_none(), "an exec was sent");
    }
}

#[test]
fn stat_kinds_follow_the_mode() {
    for (mode, kind) in [
        (FILE, ContainerFileKind::File),
        (DIRECTORY, ContainerFileKind::Directory),
        (LINK, ContainerFileKind::Symlink),
        (0o140_755, ContainerFileKind::Special),
        (0o010_644, ContainerFileKind::Special),
    ] {
        let stat = FileStat {
            mode,
            size: 0,
            modified: 0,
            device: 1,
            inode: 3,
        };
        assert_eq!(stat.kind(), kind);
    }
}
