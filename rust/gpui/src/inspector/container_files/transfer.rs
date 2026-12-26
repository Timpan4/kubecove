//! One confirmed transfer: it runs once, shows its progress, and ends with the open detail or with
//! its Pod.

use super::super::Inspector;
use super::super::detail::Detail;
use super::super::navigation_state::same_resource;
use super::super::request::InFlight;
use super::{model, open};
use gpui_kit::{Context, Window};
use kubecove_lib::models::{
    AppError, AppErrorKind, ContainerTransfer, ContainerTransferDirection,
    ContainerTransferFailure, ContainerTransferFailureKind, ContainerTransferReview,
    ContainerTransferState,
};
use std::{path::PathBuf, time::Duration};

const POD_REPLACED: &str = "The Pod was replaced, so this transfer was stopped.";
const POLL_INTERVAL: Duration = Duration::from_millis(500);

/// One confirmed review. Its only attempt runs until `run` is empty.
pub(super) struct Transfer {
    pub(super) progress: ContainerTransfer,
    pub(super) run: Option<Run>,
}

pub(super) struct Run {
    /// Dropping it cancels the copy.
    _call: InFlight,
    _poll: InFlight,
    /// A cancel was asked for. The call then ends by itself, and only its answer says how.
    cancel: Option<InFlight>,
    /// Another Pod has the name now, so the cancel is asked for until the call ends.
    pod_replaced: bool,
}

impl Run {
    pub(super) fn stopping(&self) -> bool {
        self.cancel.is_some() || self.pod_replaced
    }
}

/// How a transfer ended whose call returned an error. `known` is what Rust still knows about it.
fn lost(
    started: &ContainerTransfer,
    error: AppError,
    known: Result<ContainerTransfer, AppError>,
) -> ContainerTransfer {
    let never_started = match known {
        Ok(known) if known.state.is_final() => return known,
        Ok(_) => false,
        Err(error) => error.kind == AppErrorKind::NotFound,
    };
    // Only an upload that started can have changed the container.
    if started.direction == ContainerTransferDirection::Upload && !never_started {
        let message = format!(
            "{}. {} may or may not be there. KubeCove does not send it again. Check the directory first.",
            error.message.trim_end_matches('.'),
            started.path
        );
        return ended(started, ContainerTransferState::Unconfirmed, message);
    }
    ended(started, ContainerTransferState::Failed, error.message)
}

fn ended(
    transfer: &ContainerTransfer,
    state: ContainerTransferState,
    message: String,
) -> ContainerTransfer {
    ContainerTransfer {
        state,
        failure: Some(ContainerTransferFailure {
            kind: ContainerTransferFailureKind::ConnectionLost,
            message,
        }),
        ..transfer.clone()
    }
}

impl Inspector {
    /// Runs a confirmed review. This is its only attempt.
    pub(super) fn start_container_transfer(
        &mut self,
        review: ContainerTransferReview,
        local: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = review.review_id.clone() else {
            return;
        };
        let call = match review.direction {
            ContainerTransferDirection::Download => {
                self.backend.download_container_file(id.clone(), local)
            }
            ContainerTransferDirection::Upload => {
                self.backend.upload_container_file(id.clone(), local)
            }
        };
        let progress = ContainerTransfer {
            id: id.clone(),
            target: review.target,
            direction: review.direction,
            path: review.path,
            archive: review.archive,
            state: ContainerTransferState::Copying,
            transferred_bytes: 0,
            total_bytes: review.size,
            sha256: None,
            verification: None,
            failure: None,
            warnings: Vec::new(),
            started_at: String::new(),
            finished_at: None,
        };
        let backend = self.backend.clone();
        let started = progress.clone();
        let transfer_id = id.clone();
        let call = cx.spawn_in(window, async move |this, cx| {
            let ended = match call.await {
                Ok(transfer) => transfer,
                Err(error) => {
                    let known = backend.container_transfer(transfer_id).await;
                    lost(&started, error, known)
                }
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.end_container_transfer(ended, window, cx);
            });
        });
        let backend = self.backend.clone();
        let poll = cx.spawn(async move |this, cx| {
            loop {
                let read = backend.container_transfer(id.clone()).await;
                let running = this.update(cx, |this, cx| this.follow_container_transfer(read, cx));
                if !running.unwrap_or(false) {
                    return;
                }
                cx.background_executor().timer(POLL_INTERVAL).await;
            }
        });
        if let Some(files) = open(&mut self.detail) {
            files.transfer = Some(Transfer {
                progress,
                run: Some(Run {
                    _call: call.into(),
                    _poll: poll.into(),
                    cancel: None,
                    pod_replaced: false,
                }),
            });
        }
        cx.notify();
    }

    /// Shows the progress, and cancels a transfer whose Pod was replaced. False once it ended.
    ///
    /// The call is kept. Rust refuses a cancel while an upload is put in place, and the file can
    /// then be on a volume that the new Pod mounts.
    fn follow_container_transfer(
        &mut self,
        read: Result<ContainerTransfer, AppError>,
        cx: &mut Context<Self>,
    ) -> bool {
        let replaced = self.container_pod_replaced();
        let Some(files) = open(&mut self.detail) else {
            return false;
        };
        let Some(transfer) = &mut files.transfer else {
            return false;
        };
        let Some(run) = &mut transfer.run else {
            return false;
        };
        if replaced {
            files.pod_gone = true;
            // The user's own cancel needs no other reason.
            run.pod_replaced |= run.cancel.is_none();
        }
        let stop = run.pod_replaced && run.cancel.is_none();
        // The call brings the end. A failed or early read says nothing about the copy.
        if let Ok(progress) = read
            && !progress.state.is_final()
            && progress != transfer.progress
        {
            transfer.progress = progress;
            cx.notify();
        }
        if stop {
            self.cancel_container_transfer(cx);
        }
        true
    }

    /// Whether the watched rows or the open detail name another Pod with this name.
    fn container_pod_replaced(&self) -> bool {
        let Detail::Ready(detail) = &self.detail else {
            return false;
        };
        let Some(files) = &detail.container_files else {
            return false;
        };
        files.replaced(detail)
            || self.observation.rows().iter().any(|row| {
                row.uid.is_some() && row.uid != files.pod.uid && same_resource(row, &files.pod)
            })
    }

    fn end_container_transfer(
        &mut self,
        mut ended: ContainerTransfer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.notify();
        let Some(files) = open(&mut self.detail) else {
            return;
        };
        let run = files.transfer.as_ref().and_then(|item| item.run.as_ref());
        if ended.state == ContainerTransferState::Cancelled
            && ended.failure.is_none()
            && run.is_some_and(|run| run.pod_replaced)
        {
            ended.failure = Some(ContainerTransferFailure {
                kind: ContainerTransferFailureKind::TargetChanged,
                message: POD_REPLACED.to_owned(),
            });
        }
        let directory = model::parent(&ended.path).to_owned();
        let shown = files.listing.as_ref().map(|listing| &listing.path) == Some(&directory)
            && files.container == ended.target.container;
        let uploaded = ended.direction == ContainerTransferDirection::Upload
            && ended.state == ContainerTransferState::Completed;
        files.transfer = Some(Transfer {
            progress: ended,
            run: None,
        });
        if uploaded && shown && !files.pod_gone {
            self.read_container_directory(directory, window, cx);
        }
    }

    pub(super) fn cancel_container_transfer(&mut self, cx: &mut Context<Self>) {
        let Some(transfer) = open(&mut self.detail).and_then(|files| files.transfer.as_mut())
        else {
            return;
        };
        let Some(run) = transfer.run.as_mut().filter(|run| run.cancel.is_none()) else {
            return;
        };
        let read = self
            .backend
            .cancel_container_transfer(transfer.progress.id.clone());
        let cancel = cx.spawn(async move |this, cx| {
            let cancelled = read.await.unwrap_or(false);
            let _ = this.update(cx, |this, cx| {
                // A refused cancel can be asked again. An accepted one ends the call.
                if !cancelled
                    && let Some(files) = open(&mut this.detail)
                    && let Some(run) = files.transfer.as_mut().and_then(|item| item.run.as_mut())
                {
                    run.cancel = None;
                }
                cx.notify();
            });
        });
        run.cancel = Some(cancel.into());
        cx.notify();
    }
}
