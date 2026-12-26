// Failure modes: bytes that the server did not vouch for reach the destination; a failed transfer
// reads as a saved file; a review ID changes the request path; a partial file stays.
use super::super::session_tests::harness;
use super::super::test_server::Browser;
use super::*;
use std::fs;

const REVIEW: &str = "6f8e2f0a-7a55-4b0e-9a53-3c1f5f0c2b11";

#[tokio::test]
async fn a_remote_download_is_saved_only_when_it_matches_the_servers_transfer() {
    let harness = harness(Browser::Complete).await;
    harness.signed_in().await;
    let local = std::env::temp_dir().join(format!("kubecove-remote-files-{}", Uuid::new_v4()));
    fs::create_dir(&local).unwrap();
    let destination = local.join("server.log");
    let mut digest = Sha256Digest::default();
    digest.update(b"payload");
    let sha256 = digest.hex();
    let completed = json!({"state": "completed", "direction": "download", "sha256": sha256});
    let failed = json!({"state": "failed", "direction": "download", "sha256": sha256});
    for (review, sent, transfer, saved) in [
        (REVIEW, "payload", &completed, true),
        (REVIEW, "changed", &completed, false),
        (REVIEW, "payload", &failed, false),
        ("../invoke/x", "payload", &completed, false),
    ] {
        *harness.server.state.download.lock().unwrap() = (sent.into(), transfer.clone());
        let result = remote_download_container_file(
            review.into(),
            destination.clone(),
            State::new(harness.store.as_ref()),
        )
        .await;
        assert_eq!(
            result.is_ok_and(|transfer| transfer["state"] == "completed"),
            saved,
            "{review} {sent}"
        );
        assert_eq!(destination.exists(), saved);
        assert_eq!(fs::read_dir(&local).unwrap().count(), usize::from(saved));
        let _ = fs::remove_file(&destination);
    }
    fs::remove_dir_all(local).unwrap();
}
