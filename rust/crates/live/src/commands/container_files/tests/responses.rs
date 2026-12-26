use super::super::{ContainerDownload, download, transfer::ContainerTransferRegistry};
use super::fake::{FILE, FakeContainer, Fault};
use super::review;
use crate::models::{AppErrorKind, ContainerTransferState};
use std::time::Duration;
use tokio::sync::mpsc;

fn respond(fake: &FakeContainer, transfers: &ContainerTransferRegistry) -> ContainerDownload {
    let review = review("/app/a", None);
    let running = transfers.start("one".into(), &review);
    let (sender, chunks) = mpsc::channel(1);
    let fake = fake.clone();
    let task = crate::runtime::spawn(async move {
        let mut sink = sender.clone();
        let copied = download::copy(&fake, &review, &running, &mut sink).await;
        running.finish(copied);
        drop(sender);
    });
    ContainerDownload {
        id: "one".into(),
        transfers: transfers.clone(),
        first: None,
        chunks,
        task,
    }
}

#[tokio::test]
async fn a_response_ends_cleanly_only_after_a_copy_that_passed_its_check() {
    let fake = FakeContainer::new(&[("/app/a", FILE, b"good")]);
    let mut good = respond(&fake, &ContainerTransferRegistry::default());
    assert_eq!(good.next().await.unwrap().unwrap(), b"good");
    assert!(good.next().await.is_none());

    fake.with(|state| state.output = Some(b"evil".to_vec()));
    let mut bad = respond(&fake, &ContainerTransferRegistry::default());
    assert_eq!(bad.next().await.unwrap().unwrap(), b"evil");
    let error = bad.next().await.unwrap().unwrap_err();
    assert_eq!(error.kind, AppErrorKind::Cluster);
}

#[tokio::test]
async fn a_client_that_disconnects_cancels_its_download() {
    let fake = FakeContainer::new(&[("/app/a", FILE, b"good")]);
    fake.with(|state| state.faults.insert("cat", Fault::Hang));
    let transfers = ContainerTransferRegistry::default();
    let mut response = respond(&fake, &transfers);
    let waiting = tokio::time::timeout(Duration::from_millis(20), response.next()).await;
    assert!(waiting.is_err());
    drop(response);
    while !transfers.get("one").unwrap().state.is_final() {
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    assert_eq!(
        transfers.get("one").unwrap().state,
        ContainerTransferState::Cancelled
    );
}

use super::super::drained::Drained;

/// Tells the test when the connection closes.
struct Connection(Option<tokio::sync::oneshot::Sender<()>>);

impl Drop for Connection {
    fn drop(&mut self) {
        let _ = self.0.take().unwrap().send(());
    }
}

#[tokio::test]
async fn a_command_can_write_the_rest_after_its_reader_stopped() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt, duplex};
    let (reader, mut command) = duplex(16);
    let (closed, mut connection) = tokio::sync::oneshot::channel();
    let mut output = Drained::new(reader, Connection(Some(closed)));
    let writing = tokio::spawn(async move {
        command.write_all(&[7; 10_000]).await.unwrap();
    });
    output.read_exact(&mut [0; 8]).await.unwrap();
    assert!(connection.try_recv().is_err());
    drop(output);
    // Without a reader the command would wait here until its container restarts.
    let limit = Duration::from_secs(5);
    tokio::time::timeout(limit, writing).await.unwrap().unwrap();
    tokio::time::timeout(limit, connection)
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test(start_paused = true)]
async fn a_command_that_never_ends_keeps_its_connection_only_for_a_while() {
    let (reader, _command) = tokio::io::duplex(16);
    let (closed, connection) = tokio::sync::oneshot::channel();
    drop(Drained::new(reader, Connection(Some(closed))));
    tokio::time::timeout(Duration::from_mins(3), connection)
        .await
        .unwrap()
        .unwrap();
}
