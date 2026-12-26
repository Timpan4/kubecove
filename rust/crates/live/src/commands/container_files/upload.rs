//! From a local file or an HTTP request into the container.
//!
//! The bytes go to a new file next to the target, and one `mv` puts them in place. Until then the
//! target does not change. After it was sent, a lost answer is never read as a failure.
use super::archive::{file_header, trailer};
use super::exec::{
    Checksum, ContainerExec, Exit, IDLE_TIMEOUT, Process, Writer, checksum, collect, command, exit,
    failed, run, run_within,
};
use super::listing::stat;
use super::local::Sha256Digest;
use super::path::split;
use super::review::{UploadTarget, upload_target};
use super::transfer::{Done, Running, Stop};
use crate::models::{
    AppError, AppErrorKind, ContainerFileKind, ContainerTransferFailureKind as Kind,
    ContainerTransferReview, ContainerTransferVerification,
};
use chrono::Utc;
use futures_util::{Stream, StreamExt};
use std::{pin::pin, time::Duration};
use tokio::{io::AsyncWriteExt, time::timeout};
use uuid::Uuid;

const CLEANUP_TIMEOUT: Duration = Duration::from_secs(10);

/// Recheck the resolved directory, writable mount and file before staging and committing.
pub(super) async fn check_target<E: ContainerExec>(
    exec: &E,
    review: &ContainerTransferReview,
    reviewed: &UploadTarget,
) -> Result<(), Stop> {
    let pod = exec.check().await?;
    match upload_target(exec, &pod, &review.path).await {
        Err(error)
            if matches!(
                error.kind,
                AppErrorKind::Validation | AppErrorKind::NotFound
            ) =>
        {
            return Err(Stop::failed(Kind::FileChanged, error.message));
        }
        Err(error) => return Err(error.into()),
        Ok((current, _)) if &current == reviewed => return Ok(()),
        Ok(_) => {}
    }
    Err(Stop::failed(
        Kind::FileChanged,
        format!("{} changed since the review.", review.path),
    ))
}

/// Runs to its own end, also after a cancel, so that it can remove its partial file.
pub(super) async fn copy<E, S>(
    exec: &E,
    review: &ContainerTransferReview,
    reviewed: &UploadTarget,
    source: S,
    running: &Running,
) -> Result<Done, Stop>
where
    E: ContainerExec,
    S: Stream<Item = Result<Vec<u8>, AppError>> + Send,
{
    let path = &review.path;
    let parent = reviewed.directory.as_str();
    let name = format!(".kubecove-{}.part", Uuid::new_v4().simple());
    let temporary = format!("{}/{name}", parent.trim_end_matches('/'));
    // `tar` keeps the path an argument and reports a full disk. `-o` because the header names no
    // owner, `-p` so that the container's umask does not change the reviewed mode.
    let unpack = command(&["tar", "-x", "-o", "-p", "-f", "-", "-C", parent]);
    let started = tokio::select! {
        biased;
        () = running.cancelled() => None,
        started = exec.start(unpack, true) => Some(started),
    };
    let stop = match started {
        None => Stop::Cancelled(None),
        Some(Err(error)) => return Err(Stop::from(error).before_copy()),
        Some(Ok(process)) => {
            let copied = tokio::select! {
                biased;
                () = running.cancelled() => Err(Stop::Cancelled(None)),
                copied = send(exec, review, reviewed, process, source, &name, &temporary, running) => copied,
            };
            match copied {
                Err(stop @ (Stop::Cancelled(_) | Stop::Failed(_))) => stop,
                ended => return ended,
            }
        }
    };
    let remove = run_within(exec, &["rm", "-f", "--", &temporary], 1024, CLEANUP_TIMEOUT).await;
    let removed = remove.is_ok_and(|output| output.exit == Exit::Success);
    // The target itself can be what changed, so do not claim that it did not.
    let kept = match &stop {
        Stop::Failed(failure) if failure.kind == Kind::FileChanged => "nothing was replaced".into(),
        _ => format!("{path} did not change"),
    };
    let left = format!("a partial file can be left in {parent}.");
    Err(match stop {
        Stop::Cancelled(_) => Stop::Cancelled((!removed).then(|| format!("{kept}, but {left}"))),
        stop if removed => stop.and(&format!("The partial file was removed, and {kept}.")),
        stop if kept.starts_with('/') => stop.and(&format!("{kept}, but {left}")),
        stop => stop.and(&format!("Nothing was replaced, but {left}")),
    })
}

enum Broken {
    Stop(Stop),
    /// The command stopped reading. Its status says why.
    Pipe,
}

async fn put(stdin: &mut Writer, bytes: &[u8]) -> Result<(), Broken> {
    match timeout(IDLE_TIMEOUT, stdin.write_all(bytes)).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(_)) => Err(Broken::Pipe),
        Err(_) => Err(Broken::Stop(Stop::failed(
            Kind::ConnectionLost,
            "The container accepted nothing for two minutes.",
        ))),
    }
}

/// Streams the archive and returns the digest of what was sent. The archive stays incomplete
/// unless the bytes are the reviewed ones.
async fn stream<S>(
    review: &ContainerTransferReview,
    mode: u32,
    name: &str,
    mut stdin: Writer,
    source: S,
    running: &Running,
) -> Result<String, Broken>
where
    S: Stream<Item = Result<Vec<u8>, AppError>> + Send,
{
    let size = review.size.unwrap_or_default();
    let changed = || {
        Broken::Stop(Stop::failed(
            Kind::FileChanged,
            "The picked file changed since the review.",
        ))
    };
    let modified = u64::try_from(Utc::now().timestamp()).unwrap_or_default();
    put(&mut stdin, &file_header(name, size, mode, modified)).await?;
    let mut digest = Sha256Digest::default();
    let mut sent = 0_u64;
    let mut source = pin!(source);
    loop {
        let chunk = match timeout(IDLE_TIMEOUT, source.next()).await {
            Ok(None) => break,
            Ok(Some(Ok(chunk))) => chunk,
            Ok(Some(Err(error))) => return Err(Broken::Stop(error.into())),
            Err(_) => {
                return Err(Broken::Stop(Stop::failed(
                    Kind::ConnectionLost,
                    "No more of the file arrived for two minutes.",
                )));
            }
        };
        sent += chunk.len() as u64;
        if sent > size {
            return Err(changed());
        }
        digest.update(&chunk);
        put(&mut stdin, &chunk).await?;
        running.progress(sent);
    }
    let sha256 = digest.hex();
    if sent != size || review.sha256.as_deref() != Some(&sha256) {
        return Err(changed());
    }
    put(&mut stdin, &trailer(size)).await?;
    // Some tools read to the end of the input. An older cluster closes the whole connection here,
    // so the file itself is checked next, not only the status.
    let _ = timeout(IDLE_TIMEOUT, stdin.shutdown()).await;
    Ok(sha256)
}

#[allow(clippy::too_many_arguments)]
async fn send<E, S>(
    exec: &E,
    review: &ContainerTransferReview,
    reviewed: &UploadTarget,
    mut process: Process,
    source: S,
    name: &str,
    temporary: &str,
    running: &Running,
) -> Result<Done, Stop>
where
    E: ContainerExec,
    S: Stream<Item = Result<Vec<u8>, AppError>> + Send,
{
    let Some(stdin) = process.stdin.take() else {
        return Err(Stop::connection_lost());
    };
    let stderr = collect(process.stderr);
    let _stdout = collect(process.stdout);
    let mode = reviewed.existing.map_or(0o644, |file| file.mode & 0o777);
    let mut status = process.status;
    let sent = tokio::select! {
        biased;
        sent = stream(review, mode, name, stdin, source, running) => match sent {
            Ok(sha256) => Ok(sha256),
            Err(Broken::Stop(stop)) => return Err(stop),
            Err(Broken::Pipe) => Err(timeout(CLEANUP_TIMEOUT, &mut status).await.ok().flatten()),
        },
        ended = &mut status => Err(ended),
    };
    let sha256 = match sent {
        Ok(sha256) => {
            let status = timeout(IDLE_TIMEOUT, &mut status).await.ok().flatten();
            match exit(status.as_ref()) {
                Exit::Success | Exit::Lost => sha256,
                exit => {
                    let said = stderr.await.unwrap_or_default();
                    return Err(failed(exec.container(), "tar", &exit, &said).into());
                }
            }
        }
        Err(status) => {
            return Err(match exit(status.as_ref()) {
                Exit::Lost => Stop::connection_lost(),
                exit => {
                    let said = stderr.await.unwrap_or_default();
                    failed(exec.container(), "tar", &exit, &said).into()
                }
            });
        }
    };

    running.verifying(&sha256);
    let mismatch = || {
        Stop::failed(
            Kind::ChecksumMismatch,
            "The bytes that arrived do not match the picked file.",
        )
    };
    let arrived = stat(exec, temporary).await?;
    if !arrived.is_some_and(|file| {
        file.kind() == ContainerFileKind::File && Some(file.size) == review.size
    }) {
        return Err(mismatch());
    }
    let (verified, message) = match checksum(exec, temporary).await {
        Checksum::Sha256(theirs) if theirs == sha256 => {
            (true, "The container computed the same SHA-256.")
        }
        Checksum::Sha256(_) => return Err(mismatch()),
        Checksum::NoTool => (
            false,
            "Not verified: the container has no sha256sum. The size matches.",
        ),
        Checksum::Unavailable => (
            false,
            "Not verified: the container could not compute a checksum. The size matches.",
        ),
    };
    check_target(exec, review, reviewed).await?;
    if !running.commit() {
        return Err(Stop::Cancelled(None));
    }
    let (_, filename) = split(&review.path)
        .ok_or_else(|| Stop::failed(Kind::FileChanged, "Missing destination file name."))?;
    let destination = format!("{}/{filename}", reviewed.directory.trim_end_matches('/'));
    put_in_place(exec, &destination, temporary, reviewed).await?;
    Ok(Done {
        sha256,
        verification: ContainerTransferVerification {
            verified,
            message: message.into(),
        },
        warnings: Vec::new(),
    })
}

pub(super) async fn put_in_place<E: ContainerExec>(
    exec: &E,
    path: &str,
    temporary: &str,
    reviewed: &UploadTarget,
) -> Result<(), Stop> {
    let unconfirmed = || {
        Stop::Unconfirmed(format!(
            "The connection ended while {path} was put in place, so it may or may not be there. KubeCove does not send it again. Check the directory first."
        ))
    };
    // find substitutes {} even inside literal arguments on some implementations.
    if temporary.contains("{}") || path.contains("{}") {
        return Err(Stop::failed(
            Kind::FileChanged,
            "Cannot safely move a path containing {}.",
        ));
    }
    // check_target compared both devices and inodes. Repeat the most relevant inode
    // check inside the same exec as mv, without a shell or another API round trip.
    // find cannot compare st_dev or pin a pathname. A mount swap, inode reuse,
    // in-place edit or replacement after find's stat can still evade this guard.
    let (guard, kind, inode, mode) = match reviewed.existing {
        Some(file) => (path, "f", file.inode, "-f"),
        None => (
            reviewed.directory.as_str(),
            "d",
            reviewed.directory_id.1,
            "-n",
        ),
    };
    let inode = inode.to_string();
    // -exec ... ; is a predicate. Only print the guard after a successful exact move.
    // Unsupported predicates or -T must never lead to a less restrictive retry.
    let args = [
        "find",
        guard,
        "-maxdepth",
        "0",
        "-type",
        kind,
        "-inum",
        &inode,
        "-exec",
        "mv",
        mode,
        "-T",
        "--",
        temporary,
        path,
        ";",
        "-print",
    ];
    let output = match run(exec, &args, guard.len() + 1).await {
        Ok(output) => output,
        // Refused before the command could start.
        Err(error)
            if matches!(
                error.kind,
                AppErrorKind::Forbidden | AppErrorKind::LiveSessionTargetUnavailable
            ) =>
        {
            return Err(error.into());
        }
        Err(_) => return Err(unconfirmed()),
    };
    match output.exit {
        Exit::Success if output.stdout == format!("{guard}\n").as_bytes() => {}
        Exit::Success if output.stdout.is_empty() => {
            return Err(Stop::failed(
                Kind::FileChanged,
                format!(
                    "Could not safely move the upload to {path}. Check the target and support for mv -T."
                ),
            ));
        }
        Exit::Success | Exit::Lost => return Err(unconfirmed()),
        exit => return Err(failed(exec.container(), "find", &exit, &output.stderr).into()),
    }
    if reviewed.existing.is_some() {
        return Ok(());
    }
    // `mv -n` succeeds without a move when the file exists by now.
    match stat(exec, temporary).await {
        Ok(None) => Ok(()),
        Ok(Some(_)) => Err(Stop::failed(
            Kind::FileChanged,
            format!("Another {path} appeared during the copy."),
        )),
        Err(_) => Err(unconfirmed()),
    }
}
