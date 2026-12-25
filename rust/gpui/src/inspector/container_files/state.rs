//! The steps of the Container files section before a transfer: read a directory and review one copy.
//! Each step owns the read or the dialog it waits for, so leaving the step cancels it.

use super::super::Inspector;
use super::super::detail::Detail;
use super::super::request::InFlight;
use super::{ContainerFiles, choices, model, open};
use crate::backend::Backend;
use crate::diagnostics::Timings;
use gpui_kit::component::WindowExt;
use gpui_kit::{Context, SharedString, Window};
use kubecove_lib::models::{
    AppError, ContainerFileTarget, ContainerFilesRequest, ContainerTransferDirection,
    ContainerTransferRequest, ContainerTransferReview, ContainerUploadSource,
};
use std::{path::PathBuf, rc::Rc, sync::Arc};

#[derive(Default)]
pub(super) enum Step {
    #[default]
    Idle,
    /// The native dialog asks which file to upload.
    Picking { _read: InFlight },
    /// The review dialog is open. Nothing was copied yet.
    Review(Box<Review>),
}

pub(super) struct Review {
    pub(super) file_name: String,
    /// Carries the digest of the picked file once it was read.
    pub(super) request: ContainerTransferRequest,
    /// The picked file. `None` for a download.
    local: Option<PathBuf>,
    pub(super) stage: Stage,
}

pub(super) enum Stage {
    /// The picked file is read, and Rust checks the target and the path.
    Checking {
        _read: InFlight,
    },
    Ready {
        review: Box<ContainerTransferReview>,
        /// A new review with another overwrite choice, or the native save dialog.
        work: Option<InFlight>,
        /// Why the save dialog did not open.
        problem: Option<String>,
    },
    Refused(String),
}

impl ContainerFiles {
    pub(super) fn transferring(&self) -> bool {
        self.transfer
            .as_ref()
            .is_some_and(|transfer| transfer.run.is_some())
    }

    /// One transfer runs at a time, one review is open at a time, and the directory is settled.
    pub(super) fn can_review(&self) -> bool {
        matches!(self.step, Step::Idle) && self.read.is_none() && !self.transferring()
    }

    /// Drops what the last read showed, and the read in flight.
    fn close_directory(&mut self) {
        self.read = None;
        self.listing = None;
        self.failure = None;
    }

    /// Shows the normalized path of a read, unless the user typed another one meanwhile.
    fn show_listed_path(&self, listed: &str, window: &mut Window, cx: &mut Context<Inspector>) {
        let typed = self.path.read(cx).value().to_string();
        if typed.trim() == self.requested && typed != listed {
            let listed = listed.to_owned();
            self.path
                .update(cx, |input, cx| input.set_value(listed, window, cx));
        }
    }

    fn review_stage(&mut self) -> Option<&mut Stage> {
        match &mut self.step {
            Step::Review(review) => Some(&mut review.stage),
            _ => None,
        }
    }
}

fn request(
    target: ContainerFileTarget,
    direction: ContainerTransferDirection,
    path: String,
) -> ContainerTransferRequest {
    ContainerTransferRequest {
        target,
        direction,
        path,
        source: None,
        overwrite: false,
        kubeconfig_env_var: None,
    }
}

/// Reads the picked file unless its digest is known, then asks Rust for the review.
async fn reviewed(
    backend: Arc<dyn Backend>,
    timings: Timings,
    mut request: ContainerTransferRequest,
    local: Option<PathBuf>,
) -> Result<(Option<ContainerUploadSource>, ContainerTransferReview), AppError> {
    if let Some(local) = local
        && request.source.is_none()
    {
        request.source = Some(backend.container_upload_source(local).await?);
    }
    let source = request.source.clone();
    let read = backend.review_container_transfer(request);
    let review = timings.measure("review_container_transfer", read).await?;
    Ok((source, review))
}

impl Inspector {
    /// Shows the containers of a status that changed while the detail was open.
    pub(super) fn sync_file_containers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Detail::Ready(detail) = &self.detail else {
            return;
        };
        let Some(files) = &detail.container_files else {
            return;
        };
        if model::containers(&detail.data).eq(files.containers.iter().map(String::as_str)) {
            return;
        }
        let containers: Vec<String> = model::containers(&detail.data).map(str::to_owned).collect();
        let Some(files) = open(&mut self.detail) else {
            return;
        };
        if !containers.contains(&files.container) {
            files.container = containers.first().cloned().unwrap_or_default();
            files.close_directory();
            files.opened = false;
        }
        let selected = SharedString::from(files.container.clone());
        files.picker.update(cx, |picker, cx| {
            picker.set_items(choices(&containers), window, cx);
            picker.set_selected_value(&selected, window, cx);
        });
        files.containers = containers;
        cx.notify();
    }

    /// Another container has its own file system, so its root is read once the user browses.
    pub(super) fn choose_file_container(
        &mut self,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(files) = open(&mut self.detail).filter(|files| files.container != name) else {
            return;
        };
        files.container = name;
        files.close_directory();
        if files.opened {
            self.open_container_directory("/".to_owned(), window, cx);
        }
        cx.notify();
    }

    /// Reads a directory the user chose, and shows its path in the field.
    pub(super) fn open_container_directory(
        &mut self,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(files) = open(&mut self.detail) {
            files
                .path
                .update(cx, |input, cx| input.set_value(path.clone(), window, cx));
        }
        self.read_container_directory(path, window, cx);
    }

    /// Opens a row of the list. The row goes away with its directory, so the list takes the focus.
    pub(super) fn open_listed_directory(
        &mut self,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(files) = open(&mut self.detail) {
            window.focus(&files.list_focus, cx);
        }
        self.open_container_directory(path, window, cx);
    }

    pub(super) fn read_typed_directory(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(files) = open(&mut self.detail) else {
            return;
        };
        let path = files.path.read(cx).value().trim().to_owned();
        self.read_container_directory(path, window, cx);
    }

    pub(super) fn read_container_directory(
        &mut self,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let kubeconfig_env_var = self.session_env_var();
        let Some(files) = open(&mut self.detail) else {
            return;
        };
        let Some(target) = files.target() else {
            return;
        };
        let read = self.timings.measure(
            "list_container_files",
            self.backend.container_files(ContainerFilesRequest {
                target,
                path: path.clone(),
                kubeconfig_env_var,
            }),
        );
        files.opened = true;
        files.requested = path;
        // The detail owns this read, so it only settles the detail that started it.
        let read = cx.spawn_in(window, async move |this, cx| {
            let result = read.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if let Some(files) = open(&mut this.detail) {
                    files.close_directory();
                    match result {
                        Ok(listing) => {
                            files.show_listed_path(&listing.path, window, cx);
                            files.listing = Some(Rc::new(listing));
                        }
                        Err(error) => files.failure = Some(error),
                    }
                }
                cx.notify();
            });
        });
        files.read = Some(read.into());
        cx.notify();
    }

    /// Reviews a copy of one entry of the open directory.
    pub(super) fn review_container_download(
        &mut self,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(files) = open(&mut self.detail).filter(|files| files.can_review()) else {
            return;
        };
        let (Some(target), Some(listing)) = (files.target(), &files.listing) else {
            return;
        };
        let path = model::child(&listing.path, name);
        let request = request(target, ContainerTransferDirection::Download, path);
        self.review_container_transfer(request, name.to_owned(), None, window, cx);
    }

    /// Asks for the file to upload to the open directory. Nothing is read or sent before.
    pub(super) fn pick_container_upload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(files) = open(&mut self.detail).filter(|files| files.can_review()) else {
            return;
        };
        let (Some(target), Some(listing)) = (files.target(), &files.listing) else {
            return;
        };
        let directory = listing.path.clone();
        let read = self.backend.pick_container_upload();
        let pick = cx.spawn_in(window, async move |this, cx| {
            let picked = read.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.review_picked_file(target, &directory, picked, window, cx);
            });
        });
        files.problem = None;
        files.step = Step::Picking { _read: pick.into() };
        cx.notify();
    }

    fn review_picked_file(
        &mut self,
        target: ContainerFileTarget,
        directory: &str,
        picked: Result<Option<PathBuf>, AppError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(files) = open(&mut self.detail) else {
            return;
        };
        files.step = Step::Idle;
        cx.notify();
        let local = match picked {
            Ok(Some(local)) => local,
            Ok(None) => return,
            Err(error) => {
                files.problem = Some(error.message);
                return;
            }
        };
        let Some(name) = local.file_name().and_then(|name| name.to_str()) else {
            files.problem = Some("The name of the picked file is not valid Unicode.".to_owned());
            return;
        };
        let name = name.to_owned();
        let path = model::child(directory, &name);
        let request = request(target, ContainerTransferDirection::Upload, path);
        self.review_container_transfer(request, name, Some(local), window, cx);
    }

    fn review_container_transfer(
        &mut self,
        mut request: ContainerTransferRequest,
        file_name: String,
        local: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        request.kubeconfig_env_var = self.session_env_var();
        let check = self.check_container_transfer(request.clone(), local.clone(), window, cx);
        let Some(files) = open(&mut self.detail) else {
            return;
        };
        files.problem = None;
        files.step = Step::Review(Box::new(Review {
            file_name,
            request,
            local,
            stage: Stage::Checking { _read: check },
        }));
        self.open_container_review(window, cx);
        cx.notify();
    }

    fn check_container_transfer(
        &self,
        request: ContainerTransferRequest,
        local: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> InFlight {
        let read = reviewed(self.backend.clone(), self.timings.clone(), request, local);
        cx.spawn_in(window, async move |this, cx| {
            let result = read.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if let Some(files) = open(&mut this.detail)
                    && let Step::Review(review) = &mut files.step
                {
                    review.stage = match result {
                        Ok((source, checked)) => {
                            review.request.source = source;
                            review.file_name.clone_from(&checked.file_name);
                            Stage::Ready {
                                review: Box::new(checked),
                                work: None,
                                problem: None,
                            }
                        }
                        Err(error) => Stage::Refused(error.message),
                    };
                }
                cx.notify();
                window.refresh();
            });
        })
        .into()
    }

    /// Changes the consent to replace the file, which needs a new review.
    pub(super) fn toggle_container_overwrite(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(files) = open(&mut self.detail) else {
            return;
        };
        let Step::Review(review) = &mut files.step else {
            return;
        };
        if !matches!(review.stage, Stage::Ready { work: None, .. }) {
            return;
        }
        review.request.overwrite = !review.request.overwrite;
        let (request, local) = (review.request.clone(), review.local.clone());
        let check = self.check_container_transfer(request, local, window, cx);
        if let Some(Stage::Ready { work, .. }) =
            open(&mut self.detail).and_then(ContainerFiles::review_stage)
        {
            *work = Some(check);
        }
        cx.notify();
        window.refresh();
    }

    /// Closes the review. Nothing was copied.
    pub(super) fn close_container_review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(files) = open(&mut self.detail) else {
            return;
        };
        if !matches!(files.step, Step::Review(_)) {
            return;
        }
        files.step = Step::Idle;
        // Deferred, so a dialog close callback never re-enters this update.
        window.defer(cx, |window, cx| {
            if window.has_active_dialog(cx) {
                window.close_dialog(cx);
            }
        });
        cx.notify();
    }

    /// Starts the reviewed transfer. A download first asks where to save the file.
    pub(super) fn confirm_container_review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(files) = open(&mut self.detail).filter(|files| !files.transferring()) else {
            return;
        };
        let Step::Review(open_review) = &mut files.step else {
            return;
        };
        let local = open_review.local.clone();
        let Stage::Ready {
            review,
            work: work @ None,
            problem,
        } = &mut open_review.stage
        else {
            return;
        };
        if review.review_id.is_none() {
            return;
        }
        if let Some(local) = local {
            let review = (**review).clone();
            self.close_container_review(window, cx);
            self.start_container_transfer(review, local, window, cx);
            return;
        }
        *problem = None;
        let read = self
            .backend
            .pick_container_download(review.file_name.clone());
        let pick = cx.spawn_in(window, async move |this, cx| {
            let picked = read.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.save_container_download(picked, window, cx);
            });
        });
        *work = Some(pick.into());
        cx.notify();
        window.refresh();
    }

    /// A dismissed save dialog starts nothing and keeps the review.
    fn save_container_download(
        &mut self,
        picked: Result<Option<PathBuf>, AppError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let stage = open(&mut self.detail).and_then(ContainerFiles::review_stage);
        let Some(Stage::Ready {
            review,
            work,
            problem,
        }) = stage
        else {
            return;
        };
        match picked {
            Ok(Some(destination)) => {
                let review = (**review).clone();
                self.close_container_review(window, cx);
                self.start_container_transfer(review, destination, window, cx);
                return;
            }
            Ok(None) => {}
            Err(error) => *problem = Some(error.message),
        }
        *work = None;
        cx.notify();
        window.refresh();
    }
}
