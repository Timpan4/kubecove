use super::super::archive::Archive;
use super::super::failure::Failure;
use super::*;

#[tokio::test]
async fn a_decompression_bomb_is_refused_without_unpacking_it() {
    // 65 MiB of zeros in one file. Compressed it is far below the download limit.
    let size = 65 * 1024 * 1024;
    let mut tar = tar_header("demo/values.yaml", size);
    tar.resize(512 + size, 0);
    let bomb = gzip(&tar);
    assert!(bomb.len() < 1024 * 1024);
    assert!(matches!(
        failure_of(Archive::check(bomb, None).await),
        Failure::TooLarge(_)
    ));

    // The same behind the end marker, where a tar reader does not look.
    let mut tar = tar_header("demo/Chart.yaml", 0);
    tar.resize(1536 + size, 0);
    assert!(matches!(
        failure_of(Archive::check(gzip(&tar), None).await),
        Failure::TooLarge(_)
    ));
}

#[tokio::test]
async fn an_archive_with_too_many_files_is_refused() {
    let tar = tar_header("demo/a", 0).repeat(10_001);
    assert!(matches!(
        failure_of(Archive::check(gzip(&tar), None).await),
        Failure::TooLarge(_)
    ));
}

#[tokio::test]
async fn broken_archives_are_unreadable() {
    let mut whole = chart_archive();
    assert!(Archive::check(whole.clone(), None).await.is_ok());
    whole.truncate(whole.len() / 2);
    let negative = {
        let mut header = tar_header("demo/a", 0);
        header[124] = 0xff;
        gzip(&header)
    };
    for bytes in [
        Vec::new(),
        b"<html>not found</html>".to_vec(),
        whole,
        gzip(b""),
        gzip(&tar_header("demo/a", 4_000)),
        negative,
    ] {
        assert!(matches!(
            failure_of(Archive::check(bytes, None).await),
            Failure::Unreadable(_)
        ));
    }
}

#[test]
fn a_picked_file_has_a_limit_that_the_server_explains() {
    let picked = |bytes: usize| HelmChartFile {
        file_name: "demo.tgz".into(),
        content: STANDARD.encode(vec![0_u8; bytes]),
    };
    let file = picked(MAX_FILE_ON_SERVER + 1);
    assert!(picked_archive(&file, false).is_ok());
    let error = picked_archive(&file, true).unwrap_err();
    assert!(error.message.contains("1.4 MB"), "{}", error.message);
    assert!(picked_archive(&picked(MAX_FILE_ON_SERVER), true).is_ok());
    assert!(picked_archive(&picked(archive::MAX_ARCHIVE_BYTES + 1), false).is_err());

    assert_eq!(picked_name("C:\\Users\\sam\\demo.tgz"), "demo.tgz");
    assert_eq!(picked_name("/home/sam/"), "Chart file");
}
