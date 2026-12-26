//! Reviewed container file transfer (ADR 0049). The bytes go straight between the container, or the
//! remote server, and the file the user picked. Dropping a pending copy cancels it.
use kubecove_lib::models::{AppError, AppErrorKind};
use std::path::PathBuf;

/// The file to upload. A cancelled dialog returns `None`.
pub(super) async fn pick_source() -> Result<Option<PathBuf>, AppError> {
    let file = rfd::AsyncFileDialog::new()
        .set_title("Upload a file to the container")
        .pick_file()
        .await;
    Ok(file.map(|file| file.path().to_owned()))
}

/// Where a download goes. The dialog asks before it returns a file that exists.
pub(super) async fn pick_destination(name: String) -> Result<Option<PathBuf>, AppError> {
    let file = rfd::AsyncFileDialog::new()
        .set_title("Save the file from the container")
        .set_file_name(name)
        .save_file()
        .await;
    Ok(file.map(|file| file.path().to_owned()))
}

/// The byte routes answer with the transfer as JSON.
pub(super) fn decode<T: serde::de::DeserializeOwned>(
    value: serde_json::Value,
) -> Result<T, AppError> {
    serde_json::from_value(value).map_err(|_| {
        AppError::new(
            "Invalid remote command response",
            AppErrorKind::Serialization,
        )
    })
}

macro_rules! defaults {
    () => {
        fn container_files(
            &self,
            _request: kubecove_lib::models::ContainerFilesRequest,
        ) -> $crate::backend::Read<kubecove_lib::models::ContainerFilesListing> {
            $crate::backend::settings_integrations::unavailable("Container files unavailable")
        }
        fn review_container_transfer(
            &self,
            _request: kubecove_lib::models::ContainerTransferRequest,
        ) -> $crate::backend::Read<kubecove_lib::models::ContainerTransferReview> {
            $crate::backend::settings_integrations::unavailable("Container files unavailable")
        }
        /// The progress or result of a transfer. `NotFound` until its first byte is asked for.
        fn container_transfer(
            &self,
            _transfer_id: String,
        ) -> $crate::backend::Read<kubecove_lib::models::ContainerTransfer> {
            $crate::backend::settings_integrations::unavailable("Container files unavailable")
        }
        /// False when the transfer already ended.
        fn cancel_container_transfer(&self, _transfer_id: String) -> $crate::backend::Read<bool> {
            $crate::backend::settings_integrations::unavailable("Container files unavailable")
        }
        /// Opens the file dialog. A cancelled dialog returns `None`.
        fn pick_container_upload(&self) -> $crate::backend::Read<Option<std::path::PathBuf>> {
            $crate::backend::settings_integrations::unavailable("File dialog unavailable")
        }
        /// Opens the save dialog with `name`. It asks before it returns a file that exists.
        fn pick_container_download(
            &self,
            _name: String,
        ) -> $crate::backend::Read<Option<std::path::PathBuf>> {
            $crate::backend::settings_integrations::unavailable("File dialog unavailable")
        }
        /// Reads the picked file once, for the upload review.
        fn container_upload_source(
            &self,
            _path: std::path::PathBuf,
        ) -> $crate::backend::Read<kubecove_lib::models::ContainerUploadSource> {
            $crate::backend::settings_integrations::unavailable("Container files unavailable")
        }
        /// Runs the reviewed download once. The destination appears only after a complete copy.
        fn download_container_file(
            &self,
            _review_id: String,
            _destination: std::path::PathBuf,
        ) -> $crate::backend::Read<kubecove_lib::models::ContainerTransfer> {
            $crate::backend::settings_integrations::unavailable("Container files unavailable")
        }
        /// Runs the reviewed upload once. Never call it again for the same review.
        fn upload_container_file(
            &self,
            _review_id: String,
            _source: std::path::PathBuf,
        ) -> $crate::backend::Read<kubecove_lib::models::ContainerTransfer> {
            $crate::backend::settings_integrations::unavailable("Container files unavailable")
        }
    };
}
macro_rules! native {
    () => {
        fn container_files(
            &self,
            request: kubecove_lib::models::ContainerFilesRequest,
        ) -> $crate::backend::Read<kubecove_lib::models::ContainerFilesListing> {
            self.read(kubecove_lib::commands::list_container_files(request))
        }
        fn review_container_transfer(
            &self,
            request: kubecove_lib::models::ContainerTransferRequest,
        ) -> $crate::backend::Read<kubecove_lib::models::ContainerTransferReview> {
            let reviews = std::sync::Arc::clone(&self.container_transfer_reviews);
            self.read(async move {
                kubecove_lib::commands::review_container_transfer(
                    request,
                    kubecove_lib::runtime::State::new(reviews.as_ref()),
                )
                .await
            })
        }
        fn container_transfer(
            &self,
            transfer_id: String,
        ) -> $crate::backend::Read<kubecove_lib::models::ContainerTransfer> {
            let transfers = self.container_transfers.clone();
            self.read(async move {
                kubecove_lib::commands::get_container_transfer(
                    transfer_id,
                    kubecove_lib::runtime::State::new(&transfers),
                )
            })
        }
        fn cancel_container_transfer(&self, transfer_id: String) -> $crate::backend::Read<bool> {
            let transfers = self.container_transfers.clone();
            self.read(async move {
                kubecove_lib::commands::cancel_container_transfer(
                    transfer_id,
                    kubecove_lib::runtime::State::new(&transfers),
                )
            })
        }
        fn pick_container_upload(&self) -> $crate::backend::Read<Option<std::path::PathBuf>> {
            Box::pin($crate::backend::container_files::pick_source())
        }
        fn pick_container_download(
            &self,
            name: String,
        ) -> $crate::backend::Read<Option<std::path::PathBuf>> {
            Box::pin($crate::backend::container_files::pick_destination(name))
        }
        fn container_upload_source(
            &self,
            path: std::path::PathBuf,
        ) -> $crate::backend::Read<kubecove_lib::models::ContainerUploadSource> {
            self.read(kubecove_lib::commands::container_upload_source(path))
        }
        fn download_container_file(
            &self,
            review_id: String,
            destination: std::path::PathBuf,
        ) -> $crate::backend::Read<kubecove_lib::models::ContainerTransfer> {
            let reviews = std::sync::Arc::clone(&self.container_transfer_reviews);
            let transfers = self.container_transfers.clone();
            self.read(async move {
                kubecove_lib::commands::download_container_file(
                    review_id,
                    destination,
                    kubecove_lib::runtime::State::new(reviews.as_ref()),
                    kubecove_lib::runtime::State::new(&transfers),
                )
                .await
            })
        }
        fn upload_container_file(
            &self,
            review_id: String,
            source: std::path::PathBuf,
        ) -> $crate::backend::Read<kubecove_lib::models::ContainerTransfer> {
            let reviews = std::sync::Arc::clone(&self.container_transfer_reviews);
            let transfers = self.container_transfers.clone();
            self.read(async move {
                kubecove_lib::commands::upload_container_file(
                    review_id,
                    source,
                    kubecove_lib::runtime::State::new(reviews.as_ref()),
                    kubecove_lib::runtime::State::new(&transfers),
                )
                .await
            })
        }
    };
}
/// Expands where `remote.rs` defines `route!`. Dialogs and local files stay on this computer.
macro_rules! remote {
    () => {
        route!(
            container_files(request: kubecove_lib::models::ContainerFilesRequest)
                -> kubecove_lib::models::ContainerFilesListing,
            "list_container_files",
            serde_json::json!({"request": request})
        );
        route!(
            review_container_transfer(request: kubecove_lib::models::ContainerTransferRequest)
                -> kubecove_lib::models::ContainerTransferReview,
            "review_container_transfer",
            serde_json::json!({"request": request})
        );
        route!(
            container_transfer(transfer_id: String) -> kubecove_lib::models::ContainerTransfer,
            "get_container_transfer",
            serde_json::json!({"transferId": transfer_id})
        );
        route!(
            cancel_container_transfer(transfer_id: String) -> bool,
            "cancel_container_transfer",
            serde_json::json!({"transferId": transfer_id})
        );
        fn pick_container_upload(&self) -> $crate::backend::Read<Option<std::path::PathBuf>> {
            self.local.pick_container_upload()
        }
        fn pick_container_download(
            &self,
            name: String,
        ) -> $crate::backend::Read<Option<std::path::PathBuf>> {
            self.local.pick_container_download(name)
        }
        fn container_upload_source(
            &self,
            path: std::path::PathBuf,
        ) -> $crate::backend::Read<kubecove_lib::models::ContainerUploadSource> {
            self.local.container_upload_source(path)
        }
        fn download_container_file(
            &self,
            review_id: String,
            destination: std::path::PathBuf,
        ) -> $crate::backend::Read<kubecove_lib::models::ContainerTransfer> {
            if !self.selected() {
                return self.local.download_container_file(review_id, destination);
            }
            let remote = self.remote.clone();
            self.local.read(async move {
                let value = kubecove_host::remote::remote_download_container_file(
                    review_id,
                    destination,
                    kubecove_lib::runtime::State::new(&remote),
                )
                .await?;
                $crate::backend::container_files::decode(value)
            })
        }
        fn upload_container_file(
            &self,
            review_id: String,
            source: std::path::PathBuf,
        ) -> $crate::backend::Read<kubecove_lib::models::ContainerTransfer> {
            if !self.selected() {
                return self.local.upload_container_file(review_id, source);
            }
            let remote = self.remote.clone();
            self.local.read(async move {
                let value = kubecove_host::remote::remote_upload_container_file(
                    review_id,
                    source,
                    kubecove_lib::runtime::State::new(&remote),
                )
                .await?;
                $crate::backend::container_files::decode(value)
            })
        }
    };
}
pub(super) use {defaults, native, remote};
