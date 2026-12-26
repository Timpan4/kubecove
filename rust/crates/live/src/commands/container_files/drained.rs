//! Lets a command in the container end after `KubeCove` stops reading it.
use crate::models::MAX_CONTAINER_TRANSFER_BYTES;
use std::{
    io,
    pin::Pin,
    task::{Context, Poll},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, ReadBuf, copy, sink},
    runtime::Handle,
    time::timeout,
};

const DRAIN_TIMEOUT: Duration = Duration::from_mins(2);

/// The output of a command that reads no input. Such a command does not end with its connection:
/// the container runtime keeps the pipe open, and the command waits on it until the container
/// restarts. So when the reader stops early, the rest is read and dropped, within limits.
pub(super) struct Drained<R, O>
where
    R: AsyncRead + Send + Unpin + 'static,
    O: Send + Unpin + 'static,
{
    /// The output, and what keeps its connection open. Empty only while it is dropped.
    open: Option<(R, O)>,
}

impl<R, O> Drained<R, O>
where
    R: AsyncRead + Send + Unpin + 'static,
    O: Send + Unpin + 'static,
{
    pub(super) fn new(reader: R, owner: O) -> Self {
        Self {
            open: Some((reader, owner)),
        }
    }
}

impl<R, O> AsyncRead for Drained<R, O>
where
    R: AsyncRead + Send + Unpin + 'static,
    O: Send + Unpin + 'static,
{
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let Some((reader, _)) = &mut self.open else {
            return Poll::Ready(Ok(()));
        };
        Pin::new(reader).poll_read(context, buffer)
    }
}

impl<R, O> Drop for Drained<R, O>
where
    R: AsyncRead + Send + Unpin + 'static,
    O: Send + Unpin + 'static,
{
    fn drop(&mut self) {
        // After the end of the output this reads nothing and closes the connection at once.
        if let Some((reader, owner)) = self.open.take()
            && let Ok(runtime) = Handle::try_current()
        {
            runtime.spawn(async move {
                let mut rest = reader.take(MAX_CONTAINER_TRANSFER_BYTES);
                let _ = timeout(DRAIN_TIMEOUT, copy(&mut rest, &mut sink())).await;
                drop(owner);
            });
        }
    }
}
