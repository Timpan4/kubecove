//! The transfers of one session: progress, cancellation and how each one ended.
use crate::models::{
    AppError, AppErrorKind, ContainerTransfer, ContainerTransferFailure,
    ContainerTransferFailureKind, ContainerTransferReview, ContainerTransferState,
    ContainerTransferVerification,
};
use chrono::{SecondsFormat, Utc};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};
use tokio::sync::watch;

const MAX_RUNNING: usize = 4;
/// Ended transfers that stay readable.
const MAX_ENDED: usize = 20;

struct Entry {
    transfer: ContainerTransfer,
    cancel: watch::Sender<bool>,
    /// The new file is being put in place. A cancel can no longer promise anything.
    committed: bool,
}

/// The transfers of one session.
#[derive(Clone, Default)]
pub struct ContainerTransferRegistry {
    entries: Arc<Mutex<VecDeque<Entry>>>,
}

impl ContainerTransferRegistry {
    /// Cancels every transfer when its host owner ends.
    pub fn stop_all(&self) {
        for entry in self.lock().iter() {
            entry.cancel.send_replace(true);
        }
    }

    pub(super) fn ensure_room(&self) -> Result<(), AppError> {
        let running = self
            .lock()
            .iter()
            .filter(|entry| !entry.transfer.state.is_final())
            .count();
        if running >= MAX_RUNNING {
            return Err(AppError::new(
                "Nothing was copied. Four copies already run. Wait for one to end, or cancel it.",
                AppErrorKind::Validation,
            ));
        }
        Ok(())
    }

    pub(super) fn start(&self, id: String, review: &ContainerTransferReview) -> Running {
        let (cancel, cancelled) = watch::channel(false);
        let mut entries = self.lock();
        let ended = |entry: &Entry| entry.transfer.state.is_final();
        while entries.iter().filter(|entry| ended(entry)).count() >= MAX_ENDED {
            if let Some(oldest) = entries.iter().position(ended) {
                entries.remove(oldest);
            }
        }
        entries.push_back(Entry {
            transfer: ContainerTransfer {
                id: id.clone(),
                target: review.target.clone(),
                direction: review.direction,
                path: review.path.clone(),
                archive: review.archive,
                state: ContainerTransferState::Copying,
                transferred_bytes: 0,
                total_bytes: review.size,
                sha256: None,
                verification: None,
                failure: None,
                warnings: Vec::new(),
                started_at: now(),
                finished_at: None,
            },
            cancel,
            committed: false,
        });
        Running {
            registry: self.clone(),
            id,
            cancelled,
        }
    }

    pub(super) fn get(&self, id: &str) -> Result<ContainerTransfer, AppError> {
        self.lock()
            .iter()
            .find(|entry| entry.transfer.id == id)
            .map(|entry| entry.transfer.clone())
            .ok_or_else(|| {
                AppError::new(
                    "This transfer has not started, or it is no longer listed.",
                    AppErrorKind::NotFound,
                )
            })
    }

    /// False when the transfer ended, or when its file is already being put in place.
    pub(super) fn cancel(&self, id: &str) -> bool {
        let entries = self.lock();
        let Some(entry) = entries.iter().find(|entry| {
            entry.transfer.id == id && !entry.committed && !entry.transfer.state.is_final()
        }) else {
            return false;
        };
        entry.cancel.send_replace(true);
        true
    }

    fn lock(&self) -> MutexGuard<'_, VecDeque<Entry>> {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

/// Why a transfer did not complete.
#[derive(Debug)]
pub(super) enum Stop {
    /// Holds what was left behind, if anything.
    Cancelled(Option<String>),
    Failed(ContainerTransferFailure),
    Unconfirmed(String),
}

impl Stop {
    pub(super) fn failed(kind: ContainerTransferFailureKind, message: impl Into<String>) -> Self {
        Self::Failed(ContainerTransferFailure {
            kind,
            message: message.into(),
        })
    }

    pub(super) fn connection_lost() -> Self {
        Self::failed(
            ContainerTransferFailureKind::ConnectionLost,
            "The connection to the container ended during the copy.",
        )
    }

    /// Adds what the failure left behind.
    #[must_use]
    pub(super) fn and(mut self, consequence: &str) -> Self {
        if let Self::Failed(failure) = &mut self {
            failure.message = format!("{} {consequence}", failure.message);
        }
        self
    }

    /// For a failure before the first byte.
    #[must_use]
    pub(super) fn before_copy(mut self) -> Self {
        if let Self::Failed(failure) = &mut self {
            failure.message = format!("Nothing was copied. {}", failure.message);
        }
        self
    }
}

impl From<AppError> for Stop {
    fn from(error: AppError) -> Self {
        use ContainerTransferFailureKind as Kind;
        let kind = match error.kind {
            AppErrorKind::Forbidden | AppErrorKind::CredentialUnavailable => Kind::Denied,
            AppErrorKind::LiveSessionTargetUnavailable => Kind::TargetChanged,
            AppErrorKind::UnsupportedOperation => Kind::HelperMissing,
            AppErrorKind::Network | AppErrorKind::Transport => Kind::ConnectionLost,
            AppErrorKind::Io => Kind::LocalFile,
            _ => Kind::Container,
        };
        Self::failed(kind, error.message)
    }
}

/// The result of a transfer whose bytes do not reach the caller otherwise.
pub(super) fn result(transfer: &ContainerTransfer) -> Result<(), AppError> {
    use ContainerTransferFailureKind as Kind;
    if transfer.state == ContainerTransferState::Completed {
        return Ok(());
    }
    let Some(failure) = &transfer.failure else {
        return Err(AppError::new(
            "The copy was cancelled.",
            AppErrorKind::Cancelled,
        ));
    };
    let kind = match failure.kind {
        Kind::Denied => AppErrorKind::Forbidden,
        Kind::TargetChanged => AppErrorKind::LiveSessionTargetUnavailable,
        Kind::HelperMissing => AppErrorKind::UnsupportedOperation,
        Kind::ConnectionLost => AppErrorKind::Network,
        Kind::LocalFile => AppErrorKind::Io,
        Kind::FileChanged | Kind::ChecksumMismatch | Kind::TooLarge | Kind::Container => {
            AppErrorKind::Cluster
        }
    };
    Err(AppError::new(failure.message.clone(), kind))
}

#[derive(Debug)]
pub(super) struct Done {
    pub(super) sha256: String,
    pub(super) verification: ContainerTransferVerification,
    pub(super) warnings: Vec<String>,
}

/// One running transfer. Dropping it without [`Self::finish`] lists it as cancelled.
pub(super) struct Running {
    registry: ContainerTransferRegistry,
    id: String,
    cancelled: watch::Receiver<bool>,
}

impl Running {
    pub(super) fn progress(&self, bytes: u64) {
        self.update(|entry| entry.transfer.transferred_bytes = bytes);
    }

    pub(super) fn verifying(&self, sha256: &str) {
        self.update(|entry| {
            entry.transfer.state = ContainerTransferState::Verifying;
            entry.transfer.sha256 = Some(sha256.to_owned());
        });
    }

    /// Closes the window for a cancel. False when one arrived first.
    pub(super) fn commit(&self) -> bool {
        let mut committed = false;
        self.update(|entry| {
            committed = !*entry.cancel.borrow();
            entry.committed = committed;
        });
        committed
    }

    /// Completes when the user cancels or the session ends.
    pub(super) async fn cancelled(&self) {
        let mut cancelled = self.cancelled.clone();
        if cancelled.wait_for(|cancelled| *cancelled).await.is_err() {
            std::future::pending::<()>().await;
        }
    }

    pub(super) fn finish(self, result: Result<Done, Stop>) -> ContainerTransfer {
        let mut ended = None;
        self.update(|entry| {
            let transfer = &mut entry.transfer;
            transfer.finished_at = Some(now());
            match result {
                Ok(done) => {
                    transfer.state = ContainerTransferState::Completed;
                    transfer.sha256 = Some(done.sha256);
                    transfer.verification = Some(done.verification);
                    transfer.warnings = done.warnings;
                }
                Err(Stop::Cancelled(left)) => {
                    transfer.state = ContainerTransferState::Cancelled;
                    transfer.warnings.extend(left);
                }
                Err(Stop::Failed(failure)) => {
                    transfer.state = ContainerTransferState::Failed;
                    transfer.failure = Some(failure);
                }
                Err(Stop::Unconfirmed(message)) => {
                    transfer.state = ContainerTransferState::Unconfirmed;
                    transfer.failure = Some(ContainerTransferFailure {
                        kind: ContainerTransferFailureKind::ConnectionLost,
                        message,
                    });
                }
            }
            ended = Some(transfer.clone());
        });
        ended.expect("a running transfer is listed")
    }

    /// Does nothing once the transfer ended.
    fn update(&self, change: impl FnOnce(&mut Entry)) {
        if let Some(entry) = self
            .registry
            .lock()
            .iter_mut()
            .find(|entry| entry.transfer.id == self.id && !entry.transfer.state.is_final())
        {
            change(entry);
        }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.update(|entry| {
            entry.transfer.state = ContainerTransferState::Cancelled;
            entry.transfer.finished_at = Some(now());
        });
    }
}
