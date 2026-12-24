//! Compares an operation of an Application with the sync that was reviewed. Pure.
//!
//! The review is in the Argo CD API's field names. An Application spells two of them differently,
//! and leaves out what is empty or false.
use super::revision::{digest, same};
use crate::commands::delivery::argo::report::{items, slots, text};
use crate::commands::json::at;
use crate::models::RecoveryRequest;
use serde_json::Value;
use std::collections::BTreeSet;

/// How well an operation fits the review. The worst field decides.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Fit {
    Same,
    /// Argo CD can have filled in the difference, but the Application does not explain it now.
    Unsure,
    Different,
}

impl Fit {
    fn exact(equal: bool) -> Self {
        if equal { Self::Same } else { Self::Different }
    }

    /// For a setting that the review left to the server.
    fn filled(equal: bool) -> Self {
        if equal { Self::Same } else { Self::Unsure }
    }
}

/// `operation` is an `Operation`, pending or run. `None` when there is no reviewed sync to compare.
pub(super) fn fit(
    request: &RecoveryRequest,
    application: &Value,
    operation: &Value,
) -> Option<Fit> {
    let reviewed = request.reviewed_sync.as_ref()?;
    let ran = operation.get("sync").unwrap_or(&Value::Null);
    let flag = |name: &str| Fit::exact(is_true(reviewed, name) == is_true(ran, name));
    [
        // KubeCove never submits local manifests, and only a rollback records where it came from.
        Fit::exact(
            items(ran, "/manifests").is_empty()
                && text(ran, "/rolledBackFromRevision").is_none()
                && items(ran, "/rolledBackFromRevisions").is_empty(),
        ),
        Fit::exact(resources(reviewed) == resources(ran)),
        flag("prune"),
        flag("dryRun"),
        options(reviewed, ran, application),
        Fit::exact(strategy(reviewed) == strategy(ran)),
        revisions(request, reviewed, operation, ran),
    ]
    .into_iter()
    .max()
}

fn is_true(parent: &Value, name: &str) -> bool {
    parent.get(name) == Some(&Value::Bool(true))
}

fn resources(sync: &Value) -> BTreeSet<[&str; 4]> {
    items(sync, "/resources")
        .iter()
        .map(|resource| {
            ["/group", "/kind", "/namespace", "/name"]
                .map(|field| text(resource, field).unwrap_or_default())
        })
        .collect()
}

fn options(reviewed: &Value, ran: &Value, application: &Value) -> Fit {
    fn set(options: &[Value]) -> BTreeSet<&str> {
        options.iter().filter_map(Value::as_str).collect()
    }
    let ran = set(items(ran, "/syncOptions"));
    match reviewed.get("syncOptions").filter(|value| !value.is_null()) {
        Some(Value::Array(wanted)) => Fit::exact(set(wanted) == ran),
        Some(wanted) => Fit::exact(set(items(wanted, "/items")) == ran),
        // The server uses the options the Application had then.
        None => Fit::filled(set(items(application, "/spec/syncPolicy/syncOptions")) == ran),
    }
}

/// What a strategy changes. Argo CD uses hooks without one.
#[derive(Default, PartialEq, Eq)]
struct Strategy {
    apply_only: bool,
    force: bool,
}

fn strategy(sync: &Value) -> Strategy {
    let Some(value) = ["strategy", "syncStrategy"]
        .into_iter()
        .find_map(|name| sync.get(name).filter(|value| value.is_object()))
    else {
        return Strategy::default();
    };
    let apply = value.get("apply").filter(|apply| apply.is_object());
    let settings = apply.or_else(|| value.get("hook"));
    Strategy {
        apply_only: apply.is_some(),
        force: settings.is_some_and(|settings| is_true(settings, "force")),
    }
}

fn revisions(request: &RecoveryRequest, reviewed: &Value, operation: &Value, ran: &Value) -> Fit {
    let wanted = slots(reviewed);
    let ran = slots(ran);
    let named = |slots: &[Option<&str>]| slots.iter().any(Option::is_some);
    if !named(&ran) {
        // A retry that takes the latest revisions clears the ones it started with.
        let cleared = at(operation, "/retry/refresh") == Some(&Value::Bool(true));
        return Fit::exact(cleared || !named(&wanted));
    }
    if named(&wanted) && wanted.len() != ran.len() {
        return Fit::Different;
    }
    ran.iter()
        .enumerate()
        .filter_map(|(index, ran)| {
            let wanted = wanted.get(index).copied().flatten();
            let Some(ran) = *ran else {
                return Some(Fit::exact(wanted.is_none()));
            };
            if let Some(wanted) = wanted {
                if same(wanted, ran) {
                    return None;
                }
                if !resolves(wanted, ran) {
                    return Some(Fit::Different);
                }
            }
            // The server resolved it. Its branch can have moved since the review, which the
            // revision stage reports. After a lost answer it is a sign of another operation.
            let expected = request
                .intended_revisions
                .get(index)
                .filter(|expected| !expected.trim().is_empty())?;
            (request.submission_unconfirmed && !same(expected, ran)).then_some(Fit::Unsure)
        })
        .max()
        .unwrap_or(Fit::Same)
}

/// Whether the server can turn `wanted` into `ran`: a branch or tag into a commit, and a version
/// range into a version.
fn resolves(wanted: &str, ran: &str) -> bool {
    if digest(wanted).is_some() {
        return false;
    }
    if digest(ran).is_some() || wanted.contains(['*', '^', '~', '<', '>', '=', '|', ',', ' ']) {
        return true;
    }
    // `1.2` and `1.2.x` are ranges too, and a leading `v` is optional.
    let wanted = wanted.trim_start_matches('v');
    let ran = ran.trim_start_matches('v');
    wanted == ran
        || ran
            .strip_prefix(wanted.trim_end_matches(".x"))
            .is_some_and(|rest| rest.starts_with('.'))
}
