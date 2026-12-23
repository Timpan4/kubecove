use super::{
    log_batches::{emit_log_batch, read_log_batches},
    log_window::{LogRange, log_params},
    send,
};
use crate::commands::ClusterAccess;
use crate::models::{LogLineSource, PodLogStreamRequest, StreamMessage, StreamStatus};
use crate::runtime::Channel;
use futures_util::{AsyncBufReadExt, io::AsyncBufRead};
use k8s_openapi::api::core::v1::Pod;
use kube::api::{Api, LogParams};

pub(super) async fn run_pod_log_stream(
    stream_id: String,
    access: ClusterAccess,
    request: PodLogStreamRequest,
    range: Option<LogRange>,
    channel: Channel<StreamMessage>,
) {
    let client = if request.previous || range.is_some() {
        access.read_client(&request.cluster_context).await
    } else {
        access.stream_client(&request.cluster_context).await
    };
    let client = match client {
        Ok(client) => client,
        Err(err) => {
            send(
                &channel,
                StreamMessage::Error {
                    stream_id,
                    message: err.message,
                },
            );
            return;
        }
    };
    let pods: Api<Pod> = Api::namespaced(client, &request.namespace);
    let params = log_params(
        request.container.clone(),
        Some(super::clamp_tail_lines(request.tail_lines)),
        request.since_seconds,
        request.previous,
        range,
    );

    if !send(
        &channel,
        StreamMessage::Status {
            stream_id: stream_id.clone(),
            status: StreamStatus::Connected,
            message: if params.follow {
                "Streaming logs"
            } else {
                "Reading log snapshot"
            }
            .into(),
        },
    ) {
        return;
    }

    let source = LogLineSource {
        pod_name: request.pod_name,
        pod_uid: None,
        container: request.container,
    };
    let result = read_source(
        &pods,
        &params,
        &source,
        range,
        request.batch_lines,
        &stream_id,
        &channel,
    )
    .await;
    let terminal = match result {
        Ok(()) => StreamMessage::Stopped { stream_id },
        Err(message) => StreamMessage::Error { stream_id, message },
    };
    send(&channel, terminal);
}

pub(super) async fn read_source(
    pods: &Api<Pod>,
    params: &LogParams,
    source: &LogLineSource,
    range: Option<LogRange>,
    batch_lines: bool,
    stream_id: &str,
    channel: &Channel<StreamMessage>,
) -> Result<(), String> {
    let read = async {
        let mut logs = pods
            .log_stream(&source.pod_name, params)
            .await
            .map_err(|err| err.to_string())?;
        read_log_batches(&mut logs, stream_id, Some(source), range, |lines| {
            emit_log_batch(stream_id, Some(source), batch_lines, lines, |message| {
                send(channel, message)
            })
        })
        .await
        .map_err(|err| err.to_string())
    };
    if params.follow {
        return read.await;
    }
    let result = tokio::time::timeout(kubecove_kube::REQUEST_READ_TIMEOUT, read)
        .await
        .unwrap_or_else(|_| Err("Log snapshot timed out".into()));
    result.map_err(|message| match &source.container {
        Some(container) => format!("{}/{container}: {message}", source.pod_name),
        None => format!("{}: {message}", source.pod_name),
    })
}

// Product budget approved for a single log line; it excludes the truncation notice.
pub const MAX_LOG_LINE_BYTES: usize = 256 * 1024;
pub(super) const LOG_LINE_TRUNCATION_NOTICE: &str = " [truncated at 256 KiB]";

#[cfg(any(test, feature = "bench-support"))]
async fn read_log_line(
    reader: &mut (impl AsyncBufRead + Unpin),
) -> std::io::Result<Option<String>> {
    read_windowed_line(reader, None).await
}

pub(super) async fn read_windowed_line(
    reader: &mut (impl AsyncBufRead + Unpin),
    range: Option<LogRange>,
) -> std::io::Result<Option<String>> {
    while let Some((bytes, truncated)) = read_log_bytes(reader).await? {
        if range.is_none_or(|window| window.contains(&bytes)) {
            return decode_log_line(bytes, truncated).map(Some);
        }
        // A ready reader may supply only excluded rows. Let cancellation and
        // the snapshot deadline run even when there is no batch to flush.
        tokio::task::coop::consume_budget().await;
    }
    Ok(None)
}

async fn read_log_bytes(
    reader: &mut (impl AsyncBufRead + Unpin),
) -> std::io::Result<Option<(Vec<u8>, bool)>> {
    let mut bytes = Vec::new();
    let mut truncated = false;
    let mut saw_bytes = false;
    // Keep one extra byte to distinguish an exact-limit CRLF from an oversized line.
    loop {
        let buffer = reader.fill_buf().await?;
        if buffer.is_empty() {
            if !saw_bytes {
                return Ok(None);
            }
            break;
        }
        saw_bytes = true;
        let newline = buffer.iter().position(|byte| *byte == b'\n');
        let content_len = newline.unwrap_or(buffer.len());
        let retained = content_len.min((MAX_LOG_LINE_BYTES + 1).saturating_sub(bytes.len()));
        bytes.extend_from_slice(&buffer[..retained]);
        truncated |= content_len > retained;
        let consumed = content_len + usize::from(newline.is_some());
        reader.consume_unpin(consumed);
        if newline.is_some() {
            if bytes.last() == Some(&b'\r') && !truncated {
                bytes.pop();
            }
            break;
        }
        // A buffered source can stay ready indefinitely while an oversized line is drained.
        tokio::task::yield_now().await;
    }
    truncated |= bytes.len() > MAX_LOG_LINE_BYTES;
    bytes.truncate(MAX_LOG_LINE_BYTES);
    Ok(Some((bytes, truncated)))
}

fn decode_log_line(mut bytes: Vec<u8>, truncated: bool) -> std::io::Result<String> {
    if truncated
        && let Err(error) = std::str::from_utf8(&bytes)
        && error.error_len().is_none()
    {
        bytes.truncate(error.valid_up_to());
    }
    let mut line = String::from_utf8(bytes)
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
    if truncated {
        line.push_str(LOG_LINE_TRUNCATION_NOTICE);
    }
    Ok(line)
}

#[cfg(feature = "bench-support")]
pub async fn benchmark_read_log_line(
    reader: &mut (impl AsyncBufRead + Unpin),
) -> std::io::Result<Option<String>> {
    read_log_line(reader).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::io::{BufReader, Cursor};

    #[tokio::test]
    async fn oversized_line_is_marked_and_next_line_is_preserved() {
        let mut data = vec![b'x'; MAX_LOG_LINE_BYTES + 1];
        data.extend_from_slice(b"\nnext\n");
        let mut reader = BufReader::new(Cursor::new(data));
        let line = read_log_line(&mut reader).await.unwrap().unwrap();
        assert_eq!(
            line,
            format!("{} [truncated at 256 KiB]", "x".repeat(MAX_LOG_LINE_BYTES))
        );
        assert_eq!(
            read_log_line(&mut reader).await.unwrap().as_deref(),
            Some("next")
        );
        assert_eq!(read_log_line(&mut reader).await.unwrap(), None);
    }

    #[tokio::test]
    async fn exact_limit_and_crlf_do_not_truncate() {
        for ending in ["\n", "\r\n", ""] {
            let line = "x".repeat(MAX_LOG_LINE_BYTES);
            let mut reader = BufReader::new(Cursor::new(format!("{line}{ending}").into_bytes()));
            assert_eq!(read_log_line(&mut reader).await.unwrap(), Some(line));
            assert_eq!(read_log_line(&mut reader).await.unwrap(), None);
        }
    }

    #[tokio::test]
    async fn truncation_preserves_utf8_boundaries_and_empty_lines() {
        let prefix = "x".repeat(MAX_LOG_LINE_BYTES - 1);
        let mut reader = BufReader::new(Cursor::new(format!("{prefix}é\n\nlast").into_bytes()));
        assert_eq!(
            read_log_line(&mut reader).await.unwrap(),
            Some(format!("{prefix} [truncated at 256 KiB]"))
        );
        assert_eq!(
            read_log_line(&mut reader).await.unwrap().as_deref(),
            Some("")
        );
        assert_eq!(
            read_log_line(&mut reader).await.unwrap().as_deref(),
            Some("last")
        );
    }
}
