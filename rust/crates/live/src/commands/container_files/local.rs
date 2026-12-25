//! Files on the user's own computer. Only the desktop uses this, with a path from its file dialog.
use crate::models::{AppError, AppErrorKind, ContainerUploadSource, MAX_CONTAINER_TRANSFER_BYTES};
use ring::digest::{Context, SHA256};
use std::{
    fmt::Write as _,
    fs::{self, File, OpenOptions},
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
};
use uuid::Uuid;

/// SHA-256 over chunks.
pub struct Sha256Digest(Context);

impl Default for Sha256Digest {
    fn default() -> Self {
        Self(Context::new(&SHA256))
    }
}

impl Sha256Digest {
    pub fn update(&mut self, bytes: &[u8]) {
        self.0.update(bytes);
    }

    /// Lowercase hex.
    pub fn hex(self) -> String {
        self.0
            .finish()
            .as_ref()
            .iter()
            .fold(String::with_capacity(64), |mut hex, byte| {
                let _ = write!(hex, "{byte:02x}");
                hex
            })
    }
}

fn local(message: String, error: std::io::Error) -> AppError {
    AppError::new(message, AppErrorKind::Io).with_source(error)
}

/// A download on its way to the picked destination. The bytes go to a new private file next to it,
/// and only [`Self::commit`] puts them in place. Dropping it removes that file.
pub struct LocalDestination {
    file: Option<File>,
    temporary: PathBuf,
    destination: PathBuf,
}

impl LocalDestination {
    pub fn create(destination: PathBuf) -> Result<Self, AppError> {
        check_destination(&destination)?;
        let Some(directory) = destination.parent().filter(|_| destination.is_absolute()) else {
            return Err(AppError::new(
                "Pick a file to save to.",
                AppErrorKind::Validation,
            ));
        };
        let temporary = directory.join(format!(".kubecove-{}.part", Uuid::new_v4().simple()));
        let mut options = OpenOptions::new();
        // Never opens an existing file, nor follows a link that waits under this name.
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options.open(&temporary).map_err(|error| {
            local(
                format!("Could not write to {}.", directory.display()),
                error,
            )
        })?;
        Ok(Self {
            file: Some(file),
            temporary,
            destination,
        })
    }

    pub fn write(&mut self, bytes: &[u8]) -> Result<(), AppError> {
        let Some(file) = &mut self.file else {
            return Ok(());
        };
        file.write_all(bytes)
            .map_err(|error| local("Could not write the local file.".into(), error))
    }

    /// Replaces the destination in one step.
    pub async fn commit(self) -> Result<(), AppError> {
        tokio::task::spawn_blocking(move || self.commit_now())
            .await
            .map_err(|error| {
                AppError::new("Could not save the local file.", AppErrorKind::Internal)
                    .with_source(error)
            })?
    }

    fn commit_now(mut self) -> Result<(), AppError> {
        let save = |error| {
            local(
                format!("Could not save {}.", self.destination.display()),
                error,
            )
        };
        if let Some(file) = self.file.take() {
            file.sync_all().map_err(save)?;
        }
        check_destination(&self.destination)?;
        fs::rename(&self.temporary, &self.destination).map_err(save)?;
        // Nothing is left for the drop to remove.
        self.temporary = PathBuf::new();
        Ok(())
    }
}

impl Drop for LocalDestination {
    fn drop(&mut self) {
        // Windows cannot remove an open file.
        drop(self.file.take());
        if !self.temporary.as_os_str().is_empty() {
            let _ = fs::remove_file(&self.temporary);
        }
    }
}

fn check_destination(path: &Path) -> Result<(), AppError> {
    match fs::symlink_metadata(path) {
        Ok(found) if found.is_file() => Ok(()),
        Ok(_) => Err(AppError::new(
            format!(
                "{} is a link or not a regular file, so it is not replaced.",
                path.display()
            ),
            AppErrorKind::Io,
        )),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(local(format!("Could not read {}.", path.display()), error)),
    }
}

/// The chunks of a picked file.
pub struct LocalChunks(File);

impl LocalChunks {
    pub fn open(path: &Path) -> Result<Self, AppError> {
        let read = |error| local(format!("Could not read {}.", path.display()), error);
        // Checked before the open, which would wait on a pipe.
        if !fs::metadata(path).map_err(read)?.is_file() {
            return Err(AppError::new(
                format!("{} is not a regular file.", path.display()),
                AppErrorKind::Validation,
            ));
        }
        File::open(path).map(Self).map_err(read)
    }
}

impl Iterator for LocalChunks {
    type Item = Result<Vec<u8>, AppError>;

    fn next(&mut self) -> Option<Self::Item> {
        let mut chunk = vec![0; super::exec::CHUNK_BYTES];
        loop {
            match self.0.read(&mut chunk) {
                Ok(0) => return None,
                Ok(size) => {
                    chunk.truncate(size);
                    return Some(Ok(chunk));
                }
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                Err(error) => {
                    return Some(Err(local("Could not read the picked file.".into(), error)));
                }
            }
        }
    }
}

pub(super) fn describe(path: &Path) -> Result<ContainerUploadSource, AppError> {
    let file_name = path
        .file_name()
        .map_or_default(|name| name.to_string_lossy().into_owned());
    let mut digest = Sha256Digest::default();
    let mut size = 0;
    for chunk in LocalChunks::open(path)? {
        let chunk = chunk?;
        size += chunk.len() as u64;
        if size > MAX_CONTAINER_TRANSFER_BYTES {
            return Err(AppError::new(
                format!("{file_name} is larger than the 512 MiB limit."),
                AppErrorKind::Validation,
            ));
        }
        digest.update(&chunk);
    }
    Ok(ContainerUploadSource {
        file_name,
        size,
        sha256: digest.hex(),
    })
}
