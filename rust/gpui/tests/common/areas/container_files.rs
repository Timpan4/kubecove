//! Reviewed container file transfer (ADR 0049), exported from `tauri-dev-mock-container-files.ts`
//! with that mock's own script: what the container can do, how the next transfer ends, and what the
//! uploads wrote.
use super::super::*;
use kubecove_lib::models::{
    ContainerFileEntry, ContainerFileKind, ContainerFilesListing, ContainerFilesRequest,
    ContainerTransfer, ContainerTransferDirection, ContainerTransferRequest,
    ContainerTransferReview, ContainerTransferState, ContainerUploadSource,
};
use std::path::PathBuf;
use tokio::sync::oneshot;

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct ContainerFilesFixture {
    listings: Vec<Listing>,
    /// The answer to every read and review in a state that reaches no container.
    unreachable: Vec<Unreachable>,
    transfers: Vec<Exported>,
    #[serde(skip)]
    script: Mutex<Script>,
}

#[derive(Deserialize)]
struct Listing {
    path: String,
    result: Answer<ContainerFilesListing>,
}

#[derive(Deserialize)]
struct Unreachable {
    state: String,
    result: Answer<ContainerFilesListing>,
}

#[derive(Deserialize)]
struct Exported {
    request: ContainerTransferRequest,
    review: Answer<ContainerTransferReview>,
    ends: Vec<End>,
}

#[derive(Clone, Deserialize)]
struct End {
    state: String,
    held: ContainerTransfer,
    ended: ContainerTransfer,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Answer<T> {
    Ok(T),
    Error(AppError),
}

impl<T> Answer<T> {
    fn result(self) -> Result<T, AppError> {
        match self {
            Self::Ok(value) => Ok(value),
            Self::Error(error) => Err(error),
        }
    }
}

struct Script {
    state: String,
    hold: bool,
    writes: u64,
    /// The next picked file: its name and content.
    picked: Option<(String, String)>,
    /// The pending review and how it can end. A transfer consumes it.
    pending: Option<(ContainerTransferReview, Vec<End>)>,
    transfer: Option<ContainerTransfer>,
    held: Option<Held>,
    /// The files that uploads added, by directory.
    uploaded: Vec<(String, ContainerFileEntry)>,
}

struct Held {
    review: ContainerTransferReview,
    ends: Vec<End>,
    finish: oneshot::Sender<ContainerTransfer>,
}

impl Default for Script {
    fn default() -> Self {
        Self {
            state: "base".into(),
            hold: false,
            writes: 0,
            picked: None,
            pending: None,
            transfer: None,
            held: None,
            uploaded: Vec::new(),
        }
    }
}

impl Script {
    /// Ends a transfer the way the current state says.
    fn end(&mut self, review: &ContainerTransferReview, ends: &[End]) -> ContainerTransfer {
        let end = ends
            .iter()
            .find(|end| end.state == self.state)
            .unwrap_or_else(|| panic!("no exported end of a transfer in state {}", self.state));
        let ended = end.ended.clone();
        self.transfer = Some(ended.clone());
        if review.direction == ContainerTransferDirection::Upload
            && ended.state == ContainerTransferState::Completed
        {
            self.writes += 1;
            if review.existing.is_none() {
                let (directory, name) = review.path.rsplit_once('/').unwrap();
                self.uploaded.push((
                    directory.to_owned(),
                    ContainerFileEntry {
                        name: name.to_owned(),
                        kind: ContainerFileKind::File,
                        size: review.size,
                        modified_at: None,
                    },
                ));
            }
        }
        ended
    }

    fn wake(&mut self) {
        if let Some(held) = self.held.take() {
            let ended = self.end(&held.review, &held.ends);
            self.hold = false;
            let _ = held.finish.send(ended);
        }
    }
}

fn answer<T: Send + 'static>(result: Result<T, AppError>) -> Read<T> {
    Box::pin(async move { result })
}

fn missing(what: &str) -> AppError {
    AppError::new(
        format!("No exported container files: {what}"),
        AppErrorKind::NotFound,
    )
}

// The visual and frame harnesses share the fixture but run no scenarios.
#[allow(dead_code)]
impl ContainerFilesFixture {
    /// `configureContainerFiles` of the web mock.
    pub fn configure(&self, state: &str) {
        let mut script = self.script.lock().unwrap();
        match state {
            "hold" => {
                script.hold = true;
                return;
            }
            "release" => {
                script.state = "base".into();
                script.hold = false;
            }
            "base" => *script = Script::default(),
            state => script.state = state.into(),
        }
        // A held transfer meets the new state.
        script.wake();
    }

    pub fn writes(&self) -> u64 {
        self.script.lock().unwrap().writes
    }

    /// The file that the next upload dialog returns.
    pub fn pick(&self, name: &str, content: &str) {
        self.script.lock().unwrap().picked = Some((name.to_owned(), content.to_owned()));
    }
}

impl ContainerFilesFixture {
    fn blocked(&self) -> Option<AppError> {
        let script = self.script.lock().unwrap();
        let blocked = self
            .unreachable
            .iter()
            .find(|item| item.state == script.state)?;
        blocked.result.clone().result().err()
    }

    pub fn list(&self, request: ContainerFilesRequest) -> Read<ContainerFilesListing> {
        if let Some(error) = self.blocked() {
            return answer(Err(error));
        }
        let listing = self.listings.iter().find(|item| item.path == request.path);
        let Some(listing) = listing else {
            return answer(Err(missing(&request.path)));
        };
        let mut result = listing.result.clone().result();
        if let Ok(listing) = &mut result {
            let script = self.script.lock().unwrap();
            let added = script.uploaded.iter();
            listing.entries.extend(
                added
                    .filter(|(directory, _)| *directory == listing.path)
                    .map(|(_, entry)| entry.clone()),
            );
        }
        answer(result)
    }

    pub fn review(&self, request: ContainerTransferRequest) -> Read<ContainerTransferReview> {
        if let Some(error) = self.blocked() {
            return answer(Err(error));
        }
        // The source counts too, so the review holds the digest of the picked file.
        let exported = self.transfers.iter().find(|item| {
            item.request.direction == request.direction
                && item.request.path == request.path
                && item.request.overwrite == request.overwrite
                && item.request.source == request.source
        });
        let Some(exported) = exported else {
            return answer(Err(missing(&request.path)));
        };
        let result = exported.review.clone().result();
        if let Ok(review) = &result {
            assert_eq!(review.target, request.target, "the reviewed container");
            // A review that starts nothing also replaces the pending one.
            self.script.lock().unwrap().pending = review
                .review_id
                .is_some()
                .then(|| (review.clone(), exported.ends.clone()));
        }
        answer(result)
    }

    pub fn transfer(&self, id: &str) -> Read<ContainerTransfer> {
        let transfer = self.script.lock().unwrap().transfer.clone();
        answer(transfer.filter(|item| item.id == id).ok_or_else(|| {
            AppError::new(
                "This transfer has not started, or it is no longer listed.",
                AppErrorKind::NotFound,
            )
        }))
    }

    pub fn cancel(&self, id: &str) -> Read<bool> {
        let mut script = self.script.lock().unwrap();
        let running = script
            .transfer
            .as_mut()
            .filter(|item| item.id == id && item.state == ContainerTransferState::Copying);
        let Some(transfer) = running else {
            return answer(Ok(false));
        };
        transfer.state = ContainerTransferState::Cancelled;
        let cancelled = transfer.clone();
        script.hold = false;
        if let Some(held) = script.held.take() {
            let _ = held.finish.send(cancelled);
        }
        answer(Ok(true))
    }

    pub fn picked_upload(&self) -> Read<Option<PathBuf>> {
        let script = self.script.lock().unwrap();
        let name = script.picked.as_ref().map(|(name, _)| name);
        answer(Ok(name.map(|name| std::env::temp_dir().join(name))))
    }

    /// The exported transfers hold the digests, so the fixture needs no hash of its own.
    pub fn source(&self) -> Read<ContainerUploadSource> {
        let script = self.script.lock().unwrap();
        let Some((name, content)) = &script.picked else {
            return answer(Err(missing("picked file")));
        };
        let source = self
            .transfers
            .iter()
            .filter_map(|item| item.request.source.as_ref())
            .find(|source| source.file_name == *name && source.size == content.len() as u64);
        answer(source.cloned().ok_or_else(|| missing(name)))
    }

    pub fn run(&self, id: &str, direction: ContainerTransferDirection) -> Read<ContainerTransfer> {
        let mut script = self.script.lock().unwrap();
        let reviewed = script.pending.take().filter(|(review, _)| {
            review.review_id.as_deref() == Some(id) && review.direction == direction
        });
        let Some((review, ends)) = reviewed else {
            return answer(Err(AppError::new(
                "Nothing was copied. container file transfer review is missing, superseded, or already used",
                AppErrorKind::ConfirmationRequired,
            )));
        };
        if !script.hold {
            let ended = script.end(&review, &ends);
            return answer(Ok(ended));
        }
        let (finish, finished) = oneshot::channel();
        script.transfer = ends.first().map(|end| end.held.clone());
        script.held = Some(Held {
            review,
            ends,
            finish,
        });
        Box::pin(async move {
            finished
                .await
                .map_err(|_| AppError::new("The fixture was reset.", AppErrorKind::Cancelled))
        })
    }
}

macro_rules! fixture {
    () => {
        fn container_files(
            &self,
            request: kubecove_lib::models::ContainerFilesRequest,
        ) -> Read<kubecove_lib::models::ContainerFilesListing> {
            self.areas.container_files.list(request)
        }
        fn review_container_transfer(
            &self,
            request: kubecove_lib::models::ContainerTransferRequest,
        ) -> Read<kubecove_lib::models::ContainerTransferReview> {
            self.areas.container_files.review(request)
        }
        fn container_transfer(
            &self,
            transfer_id: String,
        ) -> Read<kubecove_lib::models::ContainerTransfer> {
            self.areas.container_files.transfer(&transfer_id)
        }
        fn cancel_container_transfer(&self, transfer_id: String) -> Read<bool> {
            self.areas.container_files.cancel(&transfer_id)
        }
        fn pick_container_upload(&self) -> Read<Option<std::path::PathBuf>> {
            self.areas.container_files.picked_upload()
        }
        fn pick_container_download(&self, name: String) -> Read<Option<std::path::PathBuf>> {
            Box::pin(async move { Ok(Some(std::env::temp_dir().join(name))) })
        }
        fn container_upload_source(
            &self,
            _: std::path::PathBuf,
        ) -> Read<kubecove_lib::models::ContainerUploadSource> {
            self.areas.container_files.source()
        }
        fn download_container_file(
            &self,
            review_id: String,
            _: std::path::PathBuf,
        ) -> Read<kubecove_lib::models::ContainerTransfer> {
            let direction = kubecove_lib::models::ContainerTransferDirection::Download;
            self.areas.container_files.run(&review_id, direction)
        }
        fn upload_container_file(
            &self,
            review_id: String,
            _: std::path::PathBuf,
        ) -> Read<kubecove_lib::models::ContainerTransfer> {
            let direction = kubecove_lib::models::ContainerTransferDirection::Upload;
            self.areas.container_files.run(&review_id, direction)
        }
    };
}
pub(crate) use fixture;
