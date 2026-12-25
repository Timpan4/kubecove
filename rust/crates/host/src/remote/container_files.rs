//! The byte routes of container file transfer (ADR 0049). The bytes go between the server and the
//! file the user picked on this computer.
use super::{
    RemoteConnectionStore,
    client::RemoteConnection,
    current_connection,
    http::{api_url, network_error, response_value, validation_error},
};
use bytes::Bytes;
use http_body::Frame;
use kubecove_kube::runtime::State;
use kubecove_live::commands::container_files::{LocalChunks, LocalDestination, Sha256Digest};
use kubecove_models::{AppError, AppErrorKind, MAX_CONTAINER_TRANSFER_BYTES};
use reqwest::{Body, Response, header::CONTENT_TYPE};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    pin::Pin,
    task::{Context, Poll},
    time::Duration,
};
use uuid::Uuid;

/// Runs the reviewed download once. The destination appears only after a complete copy. Dropping
/// the future cancels it.
pub async fn remote_download_container_file(
    review_id: String,
    destination: PathBuf,
    store: State<'_, RemoteConnectionStore>,
) -> Result<Value, AppError> {
    let result = download(&review_id, destination, &store).await;
    if result.is_err() {
        // Forgets a sign-in the server refused during this call.
        store.summary().await;
    }
    result
}

/// Sends the reviewed file once.
pub async fn remote_upload_container_file(
    review_id: String,
    source: PathBuf,
    store: State<'_, RemoteConnectionStore>,
) -> Result<Value, AppError> {
    let result = upload(&review_id, source, &store).await;
    if result.is_err() {
        store.summary().await;
    }
    result
}

async fn download(
    review_id: &str,
    destination: PathBuf,
    store: &RemoteConnectionStore,
) -> Result<Value, AppError> {
    let mut destination = LocalDestination::create(destination)?;
    let connection = current_connection(store).await?;
    let sha256 = match receive(&connection, review_id, &mut destination).await {
        Ok(sha256) => sha256,
        // The server knows why it broke off.
        Err(error) => return ended(&connection, review_id).await.ok_or(error),
    };
    let transfer = connection
        .invoke("get_container_transfer", json!({"transferId": review_id}))
        .await?;
    if transfer["state"] != "completed" {
        return Ok(transfer);
    }
    if transfer["sha256"] != sha256.as_str() {
        return Err(AppError::new(
            "The copy does not match what the server sent. It was not saved.",
            AppErrorKind::Transport,
        ));
    }
    destination.commit().await?;
    Ok(transfer)
}

async fn receive(
    connection: &RemoteConnection,
    review_id: &str,
    destination: &mut LocalDestination,
) -> Result<String, AppError> {
    let mut response = post(connection, review_id, "download", Body::default()).await?;
    let mut digest = Sha256Digest::default();
    let mut total = 0_u64;
    while let Some(chunk) = response.chunk().await.map_err(|error| {
        AppError::new(
            "The connection to the server ended during the copy. It was not saved.",
            AppErrorKind::Network,
        )
        .with_source(error)
    })? {
        total += chunk.len() as u64;
        if total > MAX_CONTAINER_TRANSFER_BYTES {
            return Err(AppError::new(
                "The copy passed the 512 MiB limit. It was not saved.",
                AppErrorKind::Transport,
            ));
        }
        digest.update(&chunk);
        destination.write(&chunk)?;
    }
    Ok(digest.hex())
}

async fn upload(
    review_id: &str,
    source: PathBuf,
    store: &RemoteConnectionStore,
) -> Result<Value, AppError> {
    let source = Body::wrap(FileBody(LocalChunks::open(&source)?));
    let connection = current_connection(store).await?;
    let error = match post(&connection, review_id, "upload", source).await {
        Ok(response) => match response_value(response).await {
            Ok(transfer) => return Ok(transfer),
            Err(error) => connection.redact(error),
        },
        Err(error) => error,
    };
    if let Some(transfer) = ended(&connection, review_id).await {
        return Ok(transfer);
    }
    if error.kind != AppErrorKind::Network {
        return Err(error);
    }
    Err(AppError::new(
        "The connection to the server ended, so the file may or may not be there. KubeCove does not send it again. Check the directory first.",
        AppErrorKind::Network,
    )
    .with_source(error))
}

/// The transfer as the server lists it, once it ended. A server that lost the client still cleans
/// up, so this waits a moment.
async fn ended(connection: &RemoteConnection, review_id: &str) -> Option<Value> {
    for _ in 0..10 {
        let transfer = connection
            .invoke("get_container_transfer", json!({"transferId": review_id}))
            .await
            .ok()?;
        match transfer["state"].as_str()? {
            "copying" | "verifying" => tokio::time::sleep(Duration::from_millis(500)).await,
            // The copy that reached this computer was cut off all the same.
            "completed" if transfer["direction"] == "download" => return None,
            _ => return Some(transfer),
        }
    }
    None
}

async fn post(
    connection: &RemoteConnection,
    review_id: &str,
    action: &str,
    body: Body,
) -> Result<Response, AppError> {
    // It becomes a part of the URL.
    let review_id =
        Uuid::parse_str(review_id).map_err(|_| validation_error("review id is invalid"))?;
    let url = api_url(
        &connection.credentials.server_url,
        &format!("container-files/{review_id}/{action}"),
    )?;
    let response = connection
        .http
        .post(url)
        .bearer_auth(&connection.credentials.bearer_token)
        .header("X-Kubecove-Session", &connection.credentials.resume_token)
        .header(CONTENT_TYPE, "application/octet-stream")
        .body(body)
        .send()
        .await
        .map_err(network_error)?;
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let error = match response_value(response).await {
        Err(error) => connection.redact(error),
        Ok(_) => validation_error("remote server returned an invalid error response"),
    };
    connection.observe_refusal(status, &error);
    Err(error)
}

struct FileBody(LocalChunks);

impl http_body::Body for FileBody {
    type Data = Bytes;
    type Error = AppError;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, AppError>>> {
        Poll::Ready(
            self.0
                .next()
                .map(|chunk| chunk.map(|chunk| Frame::data(chunk.into()))),
        )
    }
}

#[cfg(test)]
#[path = "container_files_tests.rs"]
mod tests;
