//! Reads the log of one container and reports how that went.
use super::super::{
    log_batches::{emit_log_batch, read_log_batches},
    log_clock::LogClock,
    log_window::log_params,
    logs::MAX_LOG_LINE_BYTES,
    send,
};
use super::{
    LogSourceKey, LogStreamOptions, MAX_AGGREGATED_LOG_SOURCES, SourceEvent, SourceOutcome,
    SourceUpdate,
};
use crate::commands::pod_identity::{POD_REPLACED, container_restarts, read_pod};
use crate::models::{LogLineSource, LogSourceStatus, StreamMessage};
use crate::runtime::Channel;
use chrono::Utc;
use k8s_openapi::api::core::v1::Pod;
use kube::{Client, api::Api};
use tokio::sync::mpsc;

// All failed sources share one terminal frame, including JSON escaping.
const MAX_SOURCE_ERROR_BYTES: usize = MAX_LOG_LINE_BYTES / MAX_AGGREGATED_LOG_SOURCES;

pub(super) struct SourceReporter {
    pub(super) updates: mpsc::UnboundedSender<SourceUpdate>,
    /// Check that the name still belongs to the same Pod once the log is open.
    pub(super) verify: bool,
    /// Write a failure into the log, for a client that gets no source states.
    pub(super) inline_errors: bool,
}

impl SourceReporter {
    fn send(&self, source: &LogSourceKey, event: SourceEvent) {
        // Outside a task there is no state to update.
        if let Some(task) = tokio::task::try_id() {
            let source = source.clone();
            let _ = self.updates.send(SourceUpdate {
                task,
                source,
                event,
            });
        }
    }
}

/// How a log GET that did not open reads to the user.
fn open_failure(error: &kube::Error) -> LogSourceStatus {
    match error {
        kube::Error::Api(status) if status.code == 403 => LogSourceStatus::Denied,
        // The kubelet and API server answer 400 for a container without a log yet.
        kube::Error::Api(status)
            if status.code == 400
                && ["waiting to start", "is initializing", "host assigned"]
                    .iter()
                    .any(|text| status.message.contains(text)) =>
        {
            LogSourceStatus::Waiting
        }
        _ => LogSourceStatus::Failed,
    }
}

/// The log API takes no UID. The Pod behind the name is read after the log opened, so a
/// replacement's lines never carry the old Pod's UID.
async fn same_pod(pods: &Api<Pod>, source: &LogSourceKey) -> Result<Option<Pod>, kube::Error> {
    let pod = read_pod(pods, &source.pod_name).await?;
    Ok(pod.filter(|pod| pod.metadata.uid.as_deref() == Some(source.pod_uid.as_str())))
}

pub(super) async fn stream_log_source(
    client: Client,
    namespace: String,
    source: LogSourceKey,
    options: LogStreamOptions,
    channel: Channel<StreamMessage>,
    stream_id: String,
    reporter: SourceReporter,
) -> SourceOutcome {
    let pods: Api<Pod> = Api::namespaced(client, &namespace);
    let params = log_params(
        Some(source.container.clone()),
        options.tail_lines,
        options.since_seconds,
        false,
        options.range,
    );
    let mut line_source = log_line_source(&source);
    let read = async {
        let mut logs = pods
            .log_stream(&source.pod_name, &params)
            .await
            .map_err(|error| (open_failure(&error), error.to_string()))?;
        if reporter.verify {
            let pod = same_pod(&pods, &source)
                .await
                .map_err(|error| (LogSourceStatus::Failed, error.to_string()))?
                .ok_or_else(|| (LogSourceStatus::Failed, POD_REPLACED.to_owned()))?;
            line_source.restart = container_restarts(&pod, &source.container);
        }
        reporter.send(&source, SourceEvent::Opened(line_source.restart));
        let mut clock = LogClock::new();
        read_log_batches(
            &mut logs,
            &stream_id,
            Some(&line_source),
            options.range,
            |lines| {
                if params.follow
                    && let Some(line) = lines.last()
                    && clock.observe(line, Utc::now())
                {
                    reporter.send(&source, SourceEvent::Clock(clock.offset));
                }
                emit_log_batch(
                    &stream_id,
                    Some(&line_source),
                    options.batch_lines,
                    lines,
                    |message| send(&channel, message),
                )
            },
        )
        .await
        .map_err(|error| (LogSourceStatus::Ended, error.to_string()))
    };
    let result = if params.follow {
        read.await
    } else {
        tokio::time::timeout(kubecove_kube::REQUEST_READ_TIMEOUT, read)
            .await
            .unwrap_or_else(|_| Err((LogSourceStatus::Failed, "Log snapshot timed out".to_owned())))
    };
    match result {
        Ok(()) => {
            let status = if params.follow {
                LogSourceStatus::Ended
            } else {
                LogSourceStatus::Complete
            };
            reporter.send(&source, SourceEvent::Closed(status, None));
            SourceOutcome::Finished
        }
        Err((status, message)) => {
            let mut detail = message.clone();
            bound_message(&mut detail);
            reporter.send(&source, SourceEvent::Closed(status, Some(detail)));
            if !params.follow {
                return SourceOutcome::Failed(format!(
                    "{}/{}: {message}",
                    source.pod_name, source.container
                ));
            }
            if reporter.inline_errors {
                send_source_error(&channel, &stream_id, &source, options.batch_lines, message);
            }
            SourceOutcome::Finished
        }
    }
}

pub(super) fn bound_message(message: &mut String) {
    if message.len() > MAX_SOURCE_ERROR_BYTES {
        message.truncate(message.floor_char_boundary(MAX_SOURCE_ERROR_BYTES));
        message.push('…');
    }
}

fn log_line_source(source: &LogSourceKey) -> LogLineSource {
    LogLineSource {
        pod_name: source.pod_name.clone(),
        pod_uid: source.uid(),
        container: Some(source.container.clone()),
        restart: None,
    }
}

fn send_source_error(
    channel: &Channel<StreamMessage>,
    stream_id: &str,
    source: &LogSourceKey,
    batch_lines: bool,
    message: String,
) {
    emit_log_batch(
        stream_id,
        Some(&log_line_source(source)),
        batch_lines,
        vec![format!("log stream error: {message}")],
        |message| send(channel, message),
    );
}
