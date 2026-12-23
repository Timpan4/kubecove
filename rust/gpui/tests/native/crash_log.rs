//! Failure modes: a panic leaves no record; the record quotes app data; other users can read
//! it; it grows without limit; stderr no longer shows the panic. The panic hook belongs to the
//! whole process, so a child process installs it.
use crate::scratch::Scratch;
use kubecove_gpui::crash_log;
use std::{path::PathBuf, process::Command, thread};

const DIRECTORY: &str = "KUBECOVE_CRASH_LOG_FIXTURE";

#[test]
#[ignore = "runs in the child process of the test below"]
fn panicking_process() {
    crash_log::install(&PathBuf::from(std::env::var_os(DIRECTORY).unwrap()));
    let fixed = thread::Builder::new().name("worker".into());
    let fixed = fixed.spawn(|| panic!("fixed text")).unwrap();
    assert!(fixed.join().is_err());
    let quoting = thread::spawn(|| serde_json::from_str::<bool>(r#""cluster-value""#).unwrap());
    assert!(quoting.join().is_err());
}

#[test]
fn a_panic_is_logged_without_app_data() {
    let scratch = Scratch::new("crash-log", "panic");
    // The directory does not exist on a first start.
    let directory = scratch.join("settings");
    let run = || {
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "crash_log::panicking_process", "--ignored"])
            .arg("--nocapture")
            .env(DIRECTORY, &directory)
            .output()
            .unwrap();
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert!(output.status.success(), "{stderr}");
        assert!(stderr.contains("fixed text"), "{stderr}");
        assert!(stderr.contains("cluster-value"), "{stderr}");
        std::fs::read_to_string(directory.join("crash.log")).unwrap()
    };

    let log = run();
    let lines: Vec<_> = log.lines().collect();
    assert_eq!(lines.len(), 2, "{log}");
    assert!(lines[0].contains(env!("CARGO_PKG_VERSION")), "{log}");
    assert!(lines[0].contains("thread 'worker' panicked at"), "{log}");
    assert!(lines[0].contains("crash_log.rs:"), "{log}");
    assert!(lines[0].ends_with(": fixed text"), "{log}");
    assert!(lines[1].contains("crash_log.rs:"), "{log}");
    assert!(!log.contains("cluster-value"), "{log}");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(directory.join("crash.log"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    let full = "x".repeat(65 * 1024);
    std::fs::write(directory.join("crash.log"), &full).unwrap();
    assert_eq!(run().lines().count(), 2);
    let old = std::fs::read_to_string(directory.join("crash.old.log")).unwrap();
    assert_eq!(old, full);
}
