//! A local log of panics and failed starts, because the Windows release has no console to
//! print them to.
//!
//! A panic message can quote app data: a failed `unwrap` prints the whole error, which may name
//! a server or a resource. The log therefore keeps only messages that are fixed text in the source.
use std::{
    fmt::Display,
    fs::{self, OpenOptions},
    io::{self, Write},
    panic::PanicHookInfo,
    path::{Path, PathBuf},
    sync::OnceLock,
};

/// A full log moves to `crash.old.log`, so the two files hold about twice this.
const MAX_BYTES: u64 = 64 * 1024;

static FILE: OnceLock<PathBuf> = OnceLock::new();

/// Starts logging to `crash.log` in `directory`. Panics still reach stderr. A panic that ends
/// only a background task is logged too.
pub fn install(directory: &Path) {
    if FILE.set(directory.join("crash.log")).is_err() {
        return;
    }
    let print = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |panic| {
        write(&describe(panic));
        print(panic);
    }));
}

/// Prints and logs an error that stops the app from starting. `error` must not hold cluster data.
pub fn report(problem: &str, error: &dyn Display) {
    eprintln!("{problem}: {error}");
    write(&format!("{problem}: {error}"));
}

fn describe(panic: &PanicHookInfo<'_>) -> String {
    let thread = std::thread::current();
    let thread = thread.name().unwrap_or("unnamed");
    let place = panic
        .location()
        .map_or_else(|| "an unknown place".to_owned(), ToString::to_string);
    // Formatted messages are `String`s.
    let message = panic
        .payload()
        .downcast_ref::<&'static str>()
        .unwrap_or(&"message left out, because it can quote app data");
    format!("thread '{thread}' panicked at {place}: {message}")
}

fn write(event: &str) {
    if let Some(file) = FILE.get() {
        // Nothing can show this error while the app is going down.
        let _ = append(file, event);
    }
}

fn append(file: &Path, event: &str) -> io::Result<()> {
    if fs::metadata(file).is_ok_and(|metadata| metadata.len() > MAX_BYTES) {
        fs::rename(file, file.with_file_name("crash.old.log"))?;
    }
    if let Some(directory) = file.parent() {
        fs::create_dir_all(directory)?;
    }
    let mut options = OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let time = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    // One write, so entries from two threads do not mix.
    let entry = format!(
        "{time} KubeCove {} {} {}: {event}\n",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
    );
    options.open(file)?.write_all(entry.as_bytes())
}
