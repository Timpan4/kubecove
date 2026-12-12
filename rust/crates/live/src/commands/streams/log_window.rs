//! Absolute ranges are finite snapshots of the requested tail. Kubernetes
//! only supports a lower bound, so enforce both bounds on timestamped lines.
use crate::models::{AppError, AppErrorKind, LogTimeRange};
use k8s_openapi::jiff::Timestamp;
use kube::api::LogParams;

#[derive(Clone, Copy, Debug)]
pub(super) struct LogRange {
    start: Timestamp,
    end: Timestamp,
}

impl LogRange {
    pub(super) fn contains(self, line: impl AsRef<[u8]>) -> bool {
        let line = line.as_ref();
        line.iter()
            .position(|byte| *byte == b' ')
            .and_then(|end| std::str::from_utf8(&line[..end]).ok())
            .and_then(|stamp| stamp.parse::<Timestamp>().ok())
            .is_some_and(|stamp| self.start <= stamp && stamp < self.end)
    }
}

pub(super) fn validate_range(
    range: Option<&LogTimeRange>,
    since_seconds: Option<i64>,
) -> Result<Option<LogRange>, AppError> {
    let Some(range) = range else { return Ok(None) };
    let invalid = || {
        AppError::new(
            "Use an RFC 3339 log range with start before end and no relative window.",
            AppErrorKind::Validation,
        )
    };
    let start = range.start.parse::<Timestamp>().map_err(|_| invalid())?;
    let end = range.end.parse::<Timestamp>().map_err(|_| invalid())?;
    if since_seconds.is_some() || start >= end {
        return Err(invalid());
    }
    Ok(Some(LogRange { start, end }))
}

pub(super) fn log_params(
    container: Option<String>,
    tail_lines: Option<i64>,
    since_seconds: Option<i64>,
    previous: bool,
    range: Option<LogRange>,
) -> LogParams {
    LogParams {
        container,
        tail_lines,
        since_seconds,
        previous,
        follow: !previous && range.is_none(),
        since_time: range.map(|window| window.start),
        timestamps: true,
        ..LogParams::default()
    }
}

#[cfg(test)]
#[path = "log_window_tests.rs"]
mod tests;
