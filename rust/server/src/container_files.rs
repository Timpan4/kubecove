//! The byte routes of container file transfer (ADR 0049). `guard` checks the caller and the origin,
//! as on every other route. The bytes only pass through: nothing is stored on the server.
use crate::{
    ApiError, AppState, AuthenticationRevoked,
    access::AccessIdentity,
    access_subject, authentication_ended,
    observe::{self, CommandOutcome, SessionId},
    session_header,
    sessions::Owner,
};
use axum::{
    Extension, Json,
    body::Body,
    extract::{Path, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
};
use futures_util::{StreamExt, stream};
use kubecove_lib::{
    commands::{ContainerDownload, stream_container_download, stream_container_upload},
    models::{AppError, AppErrorKind, ContainerTransfer},
    runtime::State as Managed,
};
use std::{sync::Arc, time::Instant};

type Identity = Option<Extension<AccessIdentity>>;
type Revoked = Option<Extension<AuthenticationRevoked>>;

/// Records the route once, also when the client goes away.
struct Observed {
    session_id: SessionId,
    route: &'static str,
    started: Instant,
    outcome: CommandOutcome,
}

impl Observed {
    fn new(owner: &Owner, route: &'static str) -> Self {
        Self {
            session_id: owner.session_id,
            route,
            started: Instant::now(),
            outcome: CommandOutcome::Cancelled,
        }
    }

    fn of<T>(&mut self, result: &Result<T, AppError>) {
        self.outcome = match result {
            Ok(_) => CommandOutcome::Ok,
            Err(error) => CommandOutcome::of_error(error.kind),
        };
    }
}

impl Drop for Observed {
    fn drop(&mut self) {
        observe::command_completed(
            self.session_id,
            self.route,
            self.outcome,
            self.started.elapsed(),
        );
    }
}

/// Completes when the session or the caller's authentication ends.
async fn ended(
    owner: &Owner,
    identity: &Identity,
    revoked: &Revoked,
) -> (CommandOutcome, ApiError) {
    tokio::select! {
        biased;
        () = owner.ended.cancelled() => (
            CommandOutcome::SessionEnded,
            ApiError::new(StatusCode::CONFLICT, "session opened elsewhere or expired", AppErrorKind::Session),
        ),
        () = authentication_ended(identity.as_ref(), revoked.as_ref()) => (
            CommandOutcome::AuthenticationEnded,
            ApiError::new(StatusCode::UNAUTHORIZED, "authentication expired or was revoked", AppErrorKind::Session),
        ),
    }
}

struct Sending {
    download: ContainerDownload,
    owner: Arc<Owner>,
    identity: Identity,
    revoked: Revoked,
    observed: Observed,
}

pub(crate) async fn download(
    State(state): State<Arc<AppState>>,
    Path(review_id): Path<String>,
    identity: Identity,
    revoked: Revoked,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let owner = state
        .sessions
        .owner_as(session_header(&headers)?, access_subject(identity.as_ref()))
        .await?;
    let mut observed = Observed::new(&owner, "download_container_file");
    let started = tokio::select! {
        biased;
        (outcome, error) = ended(&owner, &identity, &revoked) => {
            observed.outcome = outcome;
            return Err(error);
        }
        started = owner.backend.scoped(Box::pin(stream_container_download(
            review_id,
            Managed::new(&owner.backend.container_transfer_reviews),
            Managed::new(&owner.backend.container_transfers),
        ))) => started,
    };
    if started.is_err() {
        observed.of(&started);
    }
    let sending = Sending {
        download: started?,
        owner,
        identity,
        revoked,
        observed,
    };
    // An error breaks the response off, so the client cannot take it for the whole file.
    let body = Body::from_stream(stream::unfold(Some(sending), |sending| async move {
        let mut sending = sending?;
        let next = tokio::select! {
            biased;
            (outcome, ApiError(_, error)) = ended(&sending.owner, &sending.identity, &sending.revoked) => {
                sending.observed.outcome = outcome;
                return Some((Err(error), None));
            }
            next = sending.download.next() => next,
        };
        match next {
            Some(Ok(chunk)) => Some((Ok(chunk), Some(sending))),
            Some(Err(error)) => {
                sending.observed.outcome = CommandOutcome::of_error(error.kind);
                Some((Err(error), None))
            }
            None => {
                sending.observed.outcome = CommandOutcome::Ok;
                None
            }
        }
    }));
    // The client names the file. `attachment` keeps a browser from rendering it.
    let headers = [
        (header::CONTENT_TYPE, "application/octet-stream"),
        (header::CONTENT_DISPOSITION, "attachment"),
        (header::CACHE_CONTROL, "no-store"),
    ];
    Ok((headers, body).into_response())
}

/// Reads the raw body, which axum's 2 MiB limit does not cover. The transfer stops at the first
/// byte past the reviewed size, which is at most 512 MiB.
pub(crate) async fn upload(
    State(state): State<Arc<AppState>>,
    Path(review_id): Path<String>,
    identity: Identity,
    revoked: Revoked,
    headers: HeaderMap,
    body: Body,
) -> Result<Json<ContainerTransfer>, ApiError> {
    let owner = state
        .sessions
        .owner_as(session_header(&headers)?, access_subject(identity.as_ref()))
        .await?;
    let _request = owner.request_gate.read().await;
    let mut observed = Observed::new(&owner, "upload_container_file");
    let source = body.into_data_stream().map(|chunk| {
        chunk.map(Vec::<u8>::from).map_err(|error| {
            AppError::new(
                "The connection to the client ended during the copy.",
                AppErrorKind::Network,
            )
            .with_source(error)
        })
    });
    let result = tokio::select! {
        biased;
        (outcome, error) = ended(&owner, &identity, &revoked) => {
            observed.outcome = outcome;
            return Err(error);
        }
        result = owner.backend.scoped(Box::pin(stream_container_upload(
            review_id,
            source,
            Managed::new(&owner.backend.container_transfer_reviews),
            Managed::new(&owner.backend.container_transfers),
        ))) => result,
    };
    observed.of(&result);
    Ok(Json(result?))
}

#[cfg(test)]
#[path = "container_files_tests.rs"]
mod tests;
