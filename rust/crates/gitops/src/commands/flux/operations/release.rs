//! How a `HelmRelease` is configured to handle failures and drift, with Flux's defaults applied.
use super::target::Live;
use crate::models::{FluxReleaseSettings, FluxRemediation};
use serde_json::Value;

/// `None` for another kind.
pub(super) fn settings(live: &Live) -> Option<FluxReleaseSettings> {
    (live.kind == "HelmRelease").then(|| FluxReleaseSettings {
        install: remediation(live.at("/spec/install"), "uninstall", |_| false),
        upgrade: remediation(live.at("/spec/upgrade"), "rollback", |retries| retries > 0),
        drift_detection: live
            .text("/spec/driftDetection/mode")
            .filter(|mode| !mode.is_empty())
            .unwrap_or("disabled")
            .to_string(),
        install_failures: count(live, "/status/installFailures"),
        upgrade_failures: count(live, "/status/upgradeFailures"),
    })
}

/// Failures that count against the retry limit.
pub(super) fn failures(live: &Live) -> i64 {
    count(live, "/status/installFailures") + count(live, "/status/upgradeFailures")
}

fn count(live: &Live, pointer: &str) -> i64 {
    live.at(pointer).and_then(Value::as_i64).unwrap_or(0)
}

fn remediation(
    action: Option<&Value>,
    default: &str,
    remediates_last: impl Fn(i64) -> bool,
) -> FluxRemediation {
    let at = |pointer: &str| action.and_then(|action| action.pointer(pointer));
    let retries = at("/remediation/retries")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    FluxRemediation {
        strategy: at("/strategy/name")
            .and_then(Value::as_str)
            .map(str::to_string),
        retries,
        remediation: at("/remediation/strategy")
            .and_then(Value::as_str)
            .unwrap_or(default)
            .to_string(),
        remediate_last_failure: at("/remediation/remediateLastFailure")
            .and_then(Value::as_bool)
            .unwrap_or_else(|| remediates_last(retries)),
    }
}
