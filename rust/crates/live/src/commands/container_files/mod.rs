//! Reviewed container file transfer (ADR 0049).
//!
//! `exec` runs fixed commands in the reviewed container, `review` describes one transfer, and
//! `download` and `upload` run it. `secrets` refuses downloads of Secret values. `transfer` lists how each one goes. The bytes pass through a
//! client's own file on the desktop, and through the byte routes of `kubecove-server` otherwise.
mod archive;
mod download;
mod drained;
mod exec;
mod listing;
mod local;
mod path;
mod review;
mod secrets;
mod transfer;
mod upload;

#[cfg(test)]
mod tests;

use crate::commands::ClusterAccess;
use crate::models::{
    AppError, AppErrorKind, ContainerFileTarget, ContainerFilesListing, ContainerFilesRequest,
    ContainerTransfer, ContainerTransferDirection, ContainerTransferRequest,
    ContainerTransferReview, ContainerUploadSource,
};
use crate::runtime::{JoinHandle, State};
use download::Sink;
use exec::{ContainerExec, PodContainer};
use futures_util::{Stream, stream};
use k8s_openapi::api::core::v1::Pod;
use kubecove_kube::commands::{ConnectionFingerprint, ReviewStore, ReviewedOperation};
pub use local::{LocalChunks, LocalDestination, Sha256Digest};
use std::path::PathBuf;
use tokio::{
    sync::{mpsc, oneshot},
    time::Instant,
};
pub use transfer::ContainerTransferRegistry;
use transfer::{Running, Stop};

/// Chunks that wait for a slow HTTP client. The container is held back after them.
const WAITING_CHUNKS: usize = 4;

/// Public only as the parameter of [`ContainerTransferReviewStore`].
pub struct ReviewedContainerTransfer {
    review: ContainerTransferReview,
    kubeconfig_env_var: Option<String>,
    source_key: String,
    fingerprint: ConnectionFingerprint,
    /// The container run that was reviewed.
    run: String,
    upload: Option<review::UploadTarget>,
}

impl ReviewedOperation for ReviewedContainerTransfer {
    const LABEL: &'static str = "container file transfer";
}

pub type ContainerTransferReviewStore = ReviewStore<ReviewedContainerTransfer>;

/// The container as it runs now.
async fn open(
    access: &ClusterAccess,
    target: &ContainerFileTarget,
) -> Result<(PodContainer, Pod, String), AppError> {
    let client = access.live_session_client(&target.cluster_context).await?;
    let pod = PodContainer::new(client.clone(), target.clone(), None)
        .check()
        .await?;
    let run = exec::running(&pod, &target.container)?;
    let container = PodContainer::new(client, target.clone(), Some(run.clone()));
    Ok((container, pod, run))
}

pub async fn list_container_files(
    request: ContainerFilesRequest,
) -> Result<ContainerFilesListing, AppError> {
    review::check_request(&request.target)?;
    let path = path::normalize(&request.path)?;
    let access = ClusterAccess::resolve(request.kubeconfig_env_var.as_deref())?;
    let (container, _, _) = open(&access, &request.target).await?;
    listing::list(&container, path).await
}

pub async fn review_container_transfer(
    request: ContainerTransferRequest,
    reviews: State<'_, ContainerTransferReviewStore>,
) -> Result<ContainerTransferReview, AppError> {
    review::check_request(&request.target)?;
    let review_id = reviews.begin()?;
    let mut reviewed = match Box::pin(prepare(request)).await {
        Ok(reviewed) => reviewed,
        Err(error) => {
            reviews.discard(&review_id);
            return Err(error);
        }
    };
    if reviewed.review.existing.is_some() && !reviewed.review.overwrite {
        reviews.discard(&review_id);
        return Ok(reviewed.review);
    }
    reviewed.review.review_id = Some(review_id.clone());
    let review = reviewed.review.clone();
    reviews.complete(&review_id, reviewed)?;
    Ok(review)
}

async fn prepare(request: ContainerTransferRequest) -> Result<ReviewedContainerTransfer, AppError> {
    let access = ClusterAccess::resolve(request.kubeconfig_env_var.as_deref())?;
    let (_, fingerprint) = access
        .preview_client_bound(&request.target.cluster_context)
        .await?;
    let (container, pod, run) = open(&access, &request.target).await?;
    let (review, upload) = review::describe(&container, &pod, &request).await?;
    Ok(ReviewedContainerTransfer {
        review,
        source_key: access.source_key().to_owned(),
        fingerprint,
        run,
        upload,
        kubeconfig_env_var: request.kubeconfig_env_var,
    })
}

pub fn get_container_transfer(
    transfer_id: String,
    transfers: State<'_, ContainerTransferRegistry>,
) -> Result<ContainerTransfer, AppError> {
    transfers.get(&transfer_id)
}

pub fn cancel_container_transfer(
    transfer_id: String,
    transfers: State<'_, ContainerTransferRegistry>,
) -> Result<bool, AppError> {
    Ok(transfers.cancel(&transfer_id))
}

/// Reads the picked file once, for the upload review.
pub async fn container_upload_source(path: PathBuf) -> Result<ContainerUploadSource, AppError> {
    tokio::task::spawn_blocking(move || local::describe(&path))
        .await
        .map_err(|error| {
            AppError::new("Could not read the picked file.", AppErrorKind::Internal)
                .with_source(error)
        })?
}

/// Takes the review once. From here on every end of the transfer is listed.
fn begin(
    review_id: &str,
    direction: ContainerTransferDirection,
    reviews: &ContainerTransferReviewStore,
    transfers: &ContainerTransferRegistry,
) -> Result<(ReviewedContainerTransfer, Running, Instant), AppError> {
    if reviews.was_consumed(review_id) {
        // Its first use may have written, so this must not read as a refusal.
        return Err(AppError::new(
            "This review already started a transfer. Check that transfer before you start a new review.",
            AppErrorKind::ConfirmationRequired,
        ));
    }
    transfers.ensure_room()?;
    let nothing_copied = |mut error: AppError| {
        error.message = format!("Nothing was copied. {}", error.message);
        error
    };
    let (reviewed, deadline) = reviews.consume(review_id).map_err(nothing_copied)?;
    if reviewed.review.direction != direction {
        return Err(nothing_copied(AppError::new(
            "The review is for the other direction.",
            AppErrorKind::Validation,
        )));
    }
    let running = transfers.start(review_id.to_owned(), &reviewed.review);
    Ok((reviewed, running, deadline))
}

/// The reviewed container, over the reviewed connection.
async fn connect(reviewed: &ReviewedContainerTransfer) -> Result<PodContainer, AppError> {
    let access = ClusterAccess::resolve(reviewed.kubeconfig_env_var.as_deref())?;
    connect_through(&access, reviewed).await
}

async fn connect_through(
    access: &ClusterAccess,
    reviewed: &ReviewedContainerTransfer,
) -> Result<PodContainer, AppError> {
    let target = &reviewed.review.target;
    if access.source_key() != reviewed.source_key {
        return Err(AppError::new(
            "The kubeconfig source changed since the review.",
            AppErrorKind::Validation,
        ));
    }
    // This client sends every request once. A live client sends an exec again after a 429, 503 or
    // 504, and a second `mv` hides that the first one replaced the file.
    let client = access
        .confirmed_operation_client_bound(&target.cluster_context, &reviewed.fingerprint)
        .await?;
    Ok(PodContainer::new(
        client,
        target.clone(),
        Some(reviewed.run.clone()),
    ))
}

async fn download<S: Sink>(
    reviewed: &ReviewedContainerTransfer,
    running: Running,
    sink: S,
) -> ContainerTransfer {
    deliver(connect(reviewed), &reviewed.review, running, sink).await
}

async fn deliver<E: ContainerExec, S: Sink>(
    container: impl Future<Output = Result<E, AppError>> + Send,
    review: &ContainerTransferReview,
    running: Running,
    mut sink: S,
) -> ContainerTransfer {
    let copied = async {
        let container = container
            .await
            .map_err(|error| Stop::from(error).before_copy())?;
        download::copy(&container, review, &running, &mut sink).await
    };
    let result = tokio::select! {
        biased;
        () = running.cancelled() => Err(Stop::Cancelled(None)),
        result = copied => result,
    };
    let result = match result {
        // A cancel is refused from here on, because it could not stop the local file from being
        // replaced.
        Ok(done) if running.commit() => sink.finish().await.map(|()| done),
        stopped => {
            drop(sink);
            stopped.and(Err(Stop::Cancelled(None)))
        }
    };
    running.finish(result)
}

/// Runs the reviewed download into the file the user picked. Dropping the future cancels it.
pub async fn download_container_file(
    review_id: String,
    destination: PathBuf,
    reviews: State<'_, ContainerTransferReviewStore>,
    transfers: State<'_, ContainerTransferRegistry>,
) -> Result<ContainerTransfer, AppError> {
    // First, so that a folder without write access does not use up the review.
    let sink = LocalDestination::create(destination)?;
    let (reviewed, running, _) = begin(
        &review_id,
        ContainerTransferDirection::Download,
        &reviews,
        &transfers,
    )?;
    Ok(Box::pin(download(&reviewed, running, sink)).await)
}

/// A download as chunks, for an HTTP response. Dropping it cancels the transfer.
pub struct ContainerDownload {
    id: String,
    transfers: ContainerTransferRegistry,
    first: Option<Vec<u8>>,
    chunks: mpsc::Receiver<Vec<u8>>,
    task: JoinHandle<()>,
}

impl ContainerDownload {
    /// `None` only after a complete copy that did not fail its check. An error ends the response
    /// early, so a client never takes the bytes before it for the whole file.
    pub async fn next(&mut self) -> Option<Result<Vec<u8>, AppError>> {
        if let Some(chunk) = self.first.take() {
            return Some(Ok(chunk));
        }
        if let Some(chunk) = self.chunks.recv().await {
            return Some(Ok(chunk));
        }
        self.transfers
            .get(&self.id)
            .and_then(|ended| transfer::result(&ended))
            .err()
            .map(Err)
    }
}

impl Drop for ContainerDownload {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Starts the reviewed download and waits for its first bytes, so an early failure is an error
/// instead of an empty response.
pub async fn stream_container_download(
    review_id: String,
    reviews: State<'_, ContainerTransferReviewStore>,
    transfers: State<'_, ContainerTransferRegistry>,
) -> Result<ContainerDownload, AppError> {
    let (reviewed, running, _) = begin(
        &review_id,
        ContainerTransferDirection::Download,
        &reviews,
        &transfers,
    )?;
    let (sender, chunks) = mpsc::channel(WAITING_CHUNKS);
    let task = crate::runtime::spawn(async move {
        // The channel closes only after the end of the transfer is listed.
        let _open = sender.clone();
        download(&reviewed, running, sender).await;
    });
    let mut download = ContainerDownload {
        id: review_id,
        transfers: transfers.inner().clone(),
        first: None,
        chunks,
        task,
    };
    match download.next().await {
        Some(Ok(chunk)) => download.first = Some(chunk),
        Some(Err(error)) => return Err(error),
        None => {}
    }
    Ok(download)
}

/// Sends the file the user picked. Dropping the future cancels it.
pub async fn upload_container_file(
    review_id: String,
    source: PathBuf,
    reviews: State<'_, ContainerTransferReviewStore>,
    transfers: State<'_, ContainerTransferRegistry>,
) -> Result<ContainerTransfer, AppError> {
    let source = stream::iter(LocalChunks::open(&source)?);
    stream_container_upload(review_id, source, reviews, transfers).await
}

struct CancelOnDrop {
    transfers: ContainerTransferRegistry,
    id: String,
}

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.transfers.cancel(&self.id);
    }
}

/// Sends the chunks of an HTTP request. The bytes must be the reviewed ones. Dropping the future
/// cancels the transfer, which still removes its partial file.
pub async fn stream_container_upload<S>(
    review_id: String,
    source: S,
    reviews: State<'_, ContainerTransferReviewStore>,
    transfers: State<'_, ContainerTransferRegistry>,
) -> Result<ContainerTransfer, AppError>
where
    S: Stream<Item = Result<Vec<u8>, AppError>> + Send + 'static,
{
    let (mut reviewed, running, deadline) = begin(
        &review_id,
        ContainerTransferDirection::Upload,
        &reviews,
        &transfers,
    )?;
    let ready = async {
        let container = connect(&reviewed).await?;
        let target = reviewed.upload.take().ok_or_else(|| {
            Stop::failed(
                crate::models::ContainerTransferFailureKind::FileChanged,
                "Missing upload review.",
            )
        })?;
        upload::check_target(&container, &reviewed.review, &target).await?;
        reviews.ensure_active(deadline)?;
        Ok::<_, Stop>((container, target))
    };
    let ready = tokio::select! {
        biased;
        () = running.cancelled() => Err(Stop::Cancelled(None)),
        ready = ready => ready.map_err(Stop::before_copy),
    };
    let (container, target) = match ready {
        Ok(container) => container,
        Err(stop) => return Ok(running.finish(Err(stop))),
    };
    let _guard = CancelOnDrop {
        transfers: transfers.inner().clone(),
        id: review_id.clone(),
    };
    let (sender, ended) = oneshot::channel();
    // Its own task, so that a caller that goes away does not take the cleanup with it.
    crate::runtime::spawn(async move {
        let result = upload::copy(&container, &reviewed.review, &target, source, &running).await;
        let _ = sender.send(running.finish(result));
    });
    match ended.await {
        Ok(transfer) => Ok(transfer),
        Err(_) => transfers.get(&review_id),
    }
}
