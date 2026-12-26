//! Starts the bundled `helm-engine` for one request (ADR 0050).
//!
//! It gets the request on stdin and nothing else: no arguments, no environment, no kubeconfig and
//! no network address. It has no cluster credentials to misuse.
use super::protocol::{EngineError, PROTOCOL, Request, Response, Version};
use crate::models::{AppError, AppErrorKind};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, SystemTime};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::process::Command;
use tokio::sync::{Mutex, Semaphore, watch};

const TIMEOUT: Duration = Duration::from_secs(30);
const QUEUE_TIMEOUT: Duration = Duration::from_secs(30);
/// Decoded release records have half of this limit.
const MAX_OUTPUT_BYTES: u64 = 64 * 1024 * 1024;
/// For all sessions together. The engine ends itself at 1 GiB on Linux and Windows.
const MAX_PROCESSES: usize = 2;
static PROCESSES: Semaphore = Semaphore::const_new(MAX_PROCESSES);
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// What one backend session may use of the engine: one process at a time, until the session ends.
pub(in crate::commands::helm) struct EngineSession {
    turn: Semaphore,
    ended: watch::Sender<bool>,
}

impl Default for EngineSession {
    fn default() -> Self {
        Self {
            turn: Semaphore::new(1),
            ended: watch::Sender::new(false),
        }
    }
}

impl EngineSession {
    /// Kills the running process and refuses new ones.
    pub(in crate::commands::helm) fn close(&self) {
        self.ended.send_replace(true);
    }

    /// Waits for the session's turn and then for a place in `processes`, so one session never has
    /// more than one entry in the common queue. The end of the session drops `work`.
    pub(super) async fn limited<T>(
        &self,
        processes: &Semaphore,
        patience: Duration,
        work: impl Future<Output = Result<T, AppError>>,
    ) -> Result<T, AppError> {
        let mut ended = self.ended.subscribe();
        let ended = async move {
            let _ = ended.wait_for(|ended| *ended).await;
        };
        let queued = async {
            let turn = self.turn.acquire().await;
            let process = processes.acquire().await;
            (turn, process)
        };
        let result = async {
            let _permits = tokio::time::timeout(patience, queued)
                .await
                .map_err(|_| busy())?;
            work.await
        };
        tokio::select! {
            biased;
            () = ended => Err(AppError::new("This session has ended.", AppErrorKind::Session)),
            result = result => result,
        }
    }
}

struct Known {
    binary: PathBuf,
    changed: Option<SystemTime>,
    version: Version,
}

/// Every read of a release asks for this, so the answer is kept while the program stays the same.
/// The lock lets one process ask at a time.
static KNOWN: Mutex<Option<Known>> = Mutex::const_new(None);

pub(super) async fn version() -> Result<Version, AppError> {
    let binary = installed()?;
    let changed = std::fs::metadata(&binary)
        .and_then(|metadata| metadata.modified())
        .ok();
    let mut known = tokio::time::timeout(QUEUE_TIMEOUT, KNOWN.lock())
        .await
        .map_err(|_| busy())?;
    if let Some(known) = known
        .as_ref()
        .filter(|known| known.binary == binary && known.changed == changed)
    {
        return Ok(known.version.clone());
    }
    let version = ask_version(&binary).await?;
    *known = Some(Known {
        binary,
        changed,
        version: version.clone(),
    });
    Ok(version)
}

async fn ask_version(binary: &Path) -> Result<Version, AppError> {
    let output = run(binary, &["version"], Vec::new()).await?;
    let version: Version = serde_json::from_slice(&output).map_err(|_| unreadable())?;
    if version.protocol != PROTOCOL {
        return Err(AppError::new(
            "The installed Helm engine belongs to another KubeCove version.",
            AppErrorKind::UnsupportedOperation,
        ));
    }
    Ok(version)
}

pub(super) async fn request(
    session: &EngineSession,
    request: &Request<'_>,
) -> Result<Response, EngineFailure> {
    let binary = installed()?;
    // Both copies of the request and the answer exist only inside the limit.
    let work = async {
        let input = serde_json::to_vec(request).map_err(|error| {
            AppError::new(
                "Could not prepare the Helm request.",
                AppErrorKind::Internal,
            )
            .with_source(error)
        })?;
        let output = run(&binary, &[], input).await?;
        serde_json::from_slice::<Response>(&output).map_err(|_| unreadable())
    };
    let mut response = session.limited(&PROCESSES, QUEUE_TIMEOUT, work).await?;
    match response.error.take() {
        Some(error) => Err(EngineFailure::Refused(error)),
        None => Ok(response),
    }
}

/// `Refused` is the chart's or the user's problem. Its message can quote values, so redact it with
/// [`super::super::sensitive::Sensitive::text`] before it leaves Rust.
pub(super) enum EngineFailure {
    Unavailable(AppError),
    Refused(EngineError),
}

impl From<AppError> for EngineFailure {
    fn from(error: AppError) -> Self {
        Self::Unavailable(error)
    }
}

fn installed() -> Result<PathBuf, AppError> {
    locate().ok_or_else(|| {
        AppError::new(
            "The Helm engine is not installed, so KubeCove can only uninstall.",
            AppErrorKind::UnsupportedOperation,
        )
    })
}

/// Dropping the future kills the process.
async fn run(binary: &Path, arguments: &[&str], input: Vec<u8>) -> Result<Vec<u8>, AppError> {
    tokio::time::timeout(TIMEOUT, communicate(binary, arguments, input))
        .await
        .map_err(|_| {
            AppError::new(
                "The Helm engine did not finish within 30 seconds.",
                AppErrorKind::Cluster,
            )
        })?
}

async fn communicate(
    binary: &Path,
    arguments: &[&str],
    input: Vec<u8>,
) -> Result<Vec<u8>, AppError> {
    let mut command = Command::new(binary);
    command
        .args(arguments)
        .env_clear()
        .current_dir(std::env::temp_dir())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        // Go prints a crash there. It can quote values, so it is dropped.
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(windows)]
    {
        // The desktop app has no console, so Windows would open one. Go loads system libraries
        // below SystemRoot.
        command.creation_flags(CREATE_NO_WINDOW);
        if let Some(root) = std::env::var_os("SystemRoot") {
            command.env("SystemRoot", root);
        }
    }
    let mut child = command.spawn().map_err(broken)?;
    let mut stdin = child.stdin.take().ok_or_else(closed)?;
    let stdout = child.stdout.take().ok_or_else(closed)?;
    let write = async move {
        // The engine stops reading when it refuses a request, and its answer says why.
        let _ = stdin.write_all(&input).await;
        drop(stdin);
    };
    let read = async move {
        let mut output = Vec::new();
        stdout
            .take(MAX_OUTPUT_BYTES + 1)
            .read_to_end(&mut output)
            .await
            .map_err(broken)?;
        Ok::<_, AppError>(output)
    };
    // Reads while writing, so that neither side fills the other's pipe.
    let ((), output) = tokio::join!(write, read);
    let output = output?;
    if output.len() as u64 > MAX_OUTPUT_BYTES {
        return Err(AppError::new(
            "The rendered chart is larger than 64 MiB.",
            AppErrorKind::Validation,
        ));
    }
    if !child.wait().await.map_err(broken)?.success() {
        return Err(AppError::new(
            "The Helm engine stopped. The chart may need more memory than the engine may use.",
            AppErrorKind::Internal,
        ));
    }
    Ok(output)
}

fn broken(error: std::io::Error) -> AppError {
    AppError::new("Could not run the Helm engine.", AppErrorKind::Io).with_source(error)
}

fn closed() -> AppError {
    AppError::new("Could not talk to the Helm engine.", AppErrorKind::Io)
}

/// Without its source, because serde's message can quote a value.
fn unreadable() -> AppError {
    AppError::new(
        "The Helm engine gave an unreadable answer.",
        AppErrorKind::Serialization,
    )
}

fn busy() -> AppError {
    AppError::new(
        "The Helm engine is busy with other charts. Try again in a moment.",
        AppErrorKind::Cluster,
    )
}

/// The engine beside the running program, or the path a package sets. `PATH` is never searched.
fn locate() -> Option<PathBuf> {
    let suffix = std::env::consts::EXE_SUFFIX;
    let names = [
        format!("helm-engine{suffix}"),
        format!("helm-engine-{}{suffix}", target_triple()),
    ];
    let packaged = std::env::var_os("KUBECOVE_HELM_ENGINE").map(PathBuf::from);
    let beside = std::env::current_exe()
        .ok()
        .and_then(|program| program.parent().map(Path::to_path_buf));
    // A shipped program must not run what someone puts at the build machine's path.
    let checkout =
        cfg!(debug_assertions).then(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../bin"));
    packaged
        .into_iter()
        .chain(
            beside
                .into_iter()
                .chain(checkout)
                .flat_map(|directory| names.each_ref().map(|name| directory.join(name))),
        )
        .find(|path| path.is_file())
}

const fn target_triple() -> &'static str {
    if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        "x86_64-pc-windows-msvc"
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        "x86_64-unknown-linux-gnu"
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        "aarch64-unknown-linux-gnu"
    } else if cfg!(all(target_os = "macos", target_arch = "x86_64")) {
        "x86_64-apple-darwin"
    } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        "aarch64-apple-darwin"
    } else {
        "unknown"
    }
}
