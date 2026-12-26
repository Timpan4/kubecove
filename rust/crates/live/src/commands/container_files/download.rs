//! From the container to a local file or an HTTP response.
use super::archive::ArchiveCheck;
use super::exec::{
    CHUNK_BYTES, Checksum, ContainerExec, Exit, IDLE_TIMEOUT, checksum, collect, command, exit,
    failed,
};
use super::listing::{FileStat, stat};
use super::local::{LocalDestination, Sha256Digest};
use super::path::split;
use super::secrets;
use super::transfer::{Done, Running, Stop};
use crate::models::{
    AppErrorKind, ContainerFileKind, ContainerTransferFailureKind as Kind, ContainerTransferReview,
    ContainerTransferVerification,
};
use std::future::Future;
use tokio::{io::AsyncReadExt, sync::mpsc, time::timeout};

const NOT_SAVED: &str = "It was not saved.";

/// Where the bytes go. A sink that is dropped before [`Self::finish`] keeps nothing.
pub(super) trait Sink: Send {
    fn write(&mut self, chunk: &[u8]) -> impl Future<Output = Result<(), Stop>> + Send;
    fn finish(self) -> impl Future<Output = Result<(), Stop>> + Send;
}

impl Sink for LocalDestination {
    fn write(&mut self, chunk: &[u8]) -> impl Future<Output = Result<(), Stop>> + Send {
        let written = Self::write(self, chunk);
        std::future::ready(written.map_err(|error| Stop::from(error).and(NOT_SAVED)))
    }

    async fn finish(self) -> Result<(), Stop> {
        self.commit().await.map_err(Stop::from)
    }
}

/// A slow reader holds the container's output back instead of filling memory.
impl Sink for mpsc::Sender<Vec<u8>> {
    async fn write(&mut self, chunk: &[u8]) -> Result<(), Stop> {
        self.send(chunk.to_vec())
            .await
            .map_err(|_| Stop::Cancelled(None))
    }

    fn finish(self) -> impl Future<Output = Result<(), Stop>> + Send {
        std::future::ready(Ok(()))
    }
}

/// The object as it is now, if it is still of the reviewed kind. A log may grow in between.
async fn current<E: ContainerExec>(
    exec: &E,
    review: &ContainerTransferReview,
) -> Result<FileStat, Stop> {
    let kind = if review.archive {
        ContainerFileKind::Directory
    } else {
        ContainerFileKind::File
    };
    let found = match stat(exec, &review.path).await? {
        Some(found) if found.kind() == kind => found,
        _ => {
            return Err(Stop::failed(
                Kind::FileChanged,
                format!("{} changed since the review.", review.path),
            ));
        }
    };
    // Last before the copy: a link or a mount can have changed since the review.
    let pod = exec.check().await?;
    match secrets::check(exec, &pod, &review.path).await {
        Ok(()) => Ok(found),
        Err(error) if error.kind == AppErrorKind::Validation => {
            Err(Stop::failed(Kind::FileChanged, error.message))
        }
        Err(error) => Err(error.into()),
    }
}

pub(super) async fn copy<E: ContainerExec, S: Sink>(
    exec: &E,
    review: &ContainerTransferReview,
    running: &Running,
    sink: &mut S,
) -> Result<Done, Stop> {
    let path = review.path.as_str();
    let before = current(exec, review).await.map_err(Stop::before_copy)?;
    let (tool, arguments) = match split(path) {
        Some((parent, name)) if review.archive => (
            "tar",
            vec!["tar", "-c", "-f", "-", "-C", parent, "--", name],
        ),
        _ => ("cat", vec!["cat", "--", path]),
    };
    let mut process = exec
        .start(command(&arguments), false)
        .await
        .map_err(|error| Stop::from(error).before_copy())?;
    let stderr = collect(process.stderr);
    let mut digest = Sha256Digest::default();
    let mut archive = ArchiveCheck::default();
    let mut total = 0_u64;
    let mut buffer = vec![0_u8; CHUNK_BYTES];
    loop {
        let size = match timeout(IDLE_TIMEOUT, process.stdout.read(&mut buffer)).await {
            Ok(Ok(0)) => break,
            Ok(Ok(size)) => size,
            Ok(Err(_)) => return Err(Stop::connection_lost().and(NOT_SAVED)),
            Err(_) => {
                return Err(Stop::failed(
                    Kind::ConnectionLost,
                    "The container sent nothing for two minutes.",
                )
                .and(NOT_SAVED));
            }
        };
        total += size as u64;
        if total > review.max_bytes {
            return Err(
                Stop::failed(Kind::TooLarge, "The copy passed the 512 MiB limit.").and(NOT_SAVED),
            );
        }
        let chunk = &buffer[..size];
        digest.update(chunk);
        if review.archive {
            archive.update(chunk);
        }
        sink.write(chunk).await?;
        running.progress(total);
    }
    let status = timeout(IDLE_TIMEOUT, process.status).await.ok().flatten();
    let exit = exit(status.as_ref());
    let said = stderr.await.unwrap_or_default();
    let sha256 = digest.hex();

    if review.archive {
        let unsafe_entries = match (&exit, archive.finish()) {
            (Exit::Lost, _) => return Err(Stop::connection_lost().and(NOT_SAVED)),
            (Exit::Success | Exit::Failed(_), Some(unsafe_entries)) => unsafe_entries,
            (Exit::Success, None) => {
                return Err(
                    Stop::failed(Kind::Container, "The archive is incomplete or damaged.")
                        .and(NOT_SAVED),
                );
            }
            _ => {
                return Err(Stop::from(failed(exec.container(), tool, &exit, &said)).and(NOT_SAVED));
            }
        };
        let mut warnings = Vec::new();
        if exit != Exit::Success {
            // The archive is whole, but `tar` could not read some file or saw it change.
            warnings.push(format!(
                "tar reported a problem, so files can be missing or cut off: {said}"
            ));
        }
        if unsafe_entries > 0 {
            warnings.push(format!(
                "Entries with a path or link that leaves the directory: {unsafe_entries}. Unpack this archive with a tool that refuses them."
            ));
        }
        return Ok(Done {
            sha256,
            verification: unverified("an archive has no checksum in the container."),
            warnings,
        });
    }

    match exit {
        Exit::Success => {}
        Exit::Lost => return Err(Stop::connection_lost().and(NOT_SAVED)),
        exit => {
            return Err(Stop::from(failed(exec.container(), tool, &exit, &said)).and(NOT_SAVED));
        }
    }
    running.verifying(&sha256);
    let verification = verify(exec, path, before, total, &sha256).await?;
    Ok(Done {
        sha256,
        verification,
        warnings: Vec::new(),
    })
}

fn unverified(reason: &str) -> ContainerTransferVerification {
    ContainerTransferVerification {
        verified: false,
        message: format!("Not verified: {reason}"),
    }
}

async fn verify<E: ContainerExec>(
    exec: &E,
    path: &str,
    before: FileStat,
    total: u64,
    sha256: &str,
) -> Result<ContainerTransferVerification, Stop> {
    let checksum = checksum(exec, path).await;
    if matches!(&checksum, Checksum::Sha256(theirs) if theirs == sha256) {
        return Ok(ContainerTransferVerification {
            verified: true,
            message: "The container computed the same SHA-256.".into(),
        });
    }
    // Last, so that a write during the copy or the checksum shows.
    let after = stat(exec, path).await.ok().flatten();
    if after.is_some_and(|after| after != before) {
        return Ok(unverified("the file changed during the copy."));
    }
    if before.size == 0 && total > 0 {
        // Files under /proc and /sys are made up on each read.
        return Ok(unverified("the container reports no size for this file."));
    }
    if matches!(checksum, Checksum::Sha256(_)) || total != before.size {
        return Err(Stop::failed(
            Kind::ChecksumMismatch,
            "The copy does not match the file in the container.",
        )
        .and(NOT_SAVED));
    }
    Ok(unverified(if matches!(checksum, Checksum::NoTool) {
        "the container has no sha256sum. The size matches."
    } else {
        "the container could not compute a checksum. The size matches."
    }))
}
