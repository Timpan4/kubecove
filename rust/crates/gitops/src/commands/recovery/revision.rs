//! Compares the revisions a controller applied with the reviewed ones, source by source.
use super::stages::stage;
use crate::models::{DeliveryEvidence, RecoveryStage, RecoveryStageKind, RecoveryStageState};

/// Digits of a commit or digest that a message shows.
const SHOWN_DIGITS: usize = 12;

/// `applied` and `before` are in source order. A source without a revision is blank.
pub(super) fn compare(
    who: &str,
    intended: &[String],
    applied: &[&str],
    before: &[String],
    evidence: Vec<DeliveryEvidence>,
) -> RecoveryStage {
    let (state, message) = outcome(who, intended, applied, before);
    stage(RecoveryStageKind::Revision, state, message, evidence)
}

fn outcome(
    who: &str,
    intended: &[String],
    applied: &[&str],
    before: &[String],
) -> (RecoveryStageState, String) {
    let blank = |revision: &str| revision.trim().is_empty();
    if applied.iter().all(|revision| blank(revision)) {
        return (
            RecoveryStageState::Unknown,
            format!("{who} reports no applied revision."),
        );
    }
    let list = applied
        .iter()
        .map(|revision| shown(revision))
        .collect::<Vec<_>>()
        .join(", ");
    if intended.iter().all(|revision| blank(revision)) {
        return (
            RecoveryStageState::Confirmed,
            format!("{who} reports {list} applied, and the review named no revision to compare."),
        );
    }
    if intended.len() != applied.len() {
        return (
            RecoveryStageState::Unknown,
            format!(
                "The review named revisions for {} sources, and {who} reports {}.",
                intended.len(),
                applied.len()
            ),
        );
    }
    for (index, (wanted, applied)) in intended.iter().zip(applied).enumerate() {
        if blank(wanted) || same(wanted, applied) {
            continue;
        }
        let source = if intended.len() > 1 {
            format!(" for source {}", index + 1)
        } else {
            String::new()
        };
        if blank(applied) {
            return (
                RecoveryStageState::Unknown,
                format!("{who} reports no applied revision{source}."),
            );
        }
        let kept = before
            .get(index)
            .is_some_and(|before| same(before, applied));
        let (applied, wanted) = (shown(applied), shown(wanted));
        return if kept {
            (
                RecoveryStageState::Failed,
                format!("{who} still has {applied}{source}, not the reviewed {wanted}."),
            )
        } else {
            // Whether the other revision contains the reviewed one is not in the Kubernetes API.
            (
                RecoveryStageState::Unknown,
                format!("{who} applied {applied}{source}, while the review named {wanted}."),
            )
        };
    }
    (
        RecoveryStageState::Confirmed,
        format!("{who} reports {list} applied."),
    )
}

/// Whether two revisions name the same content. `main@sha1:6f2d...` and the bare commit do.
pub(super) fn same(left: &str, right: &str) -> bool {
    left == right
        || matches!((digest(left), digest(right)), (Some(left), Some(right)) if left == right)
}

/// The full commit or digest at the end of a revision.
pub(super) fn digest(revision: &str) -> Option<&str> {
    let hex = revision.rsplit(['@', ':', '/']).next()?;
    (hex.len() >= 40 && hex.bytes().all(|byte| byte.is_ascii_hexdigit())).then_some(hex)
}

fn shown(revision: &str) -> String {
    if revision.trim().is_empty() {
        return "no revision".into();
    }
    digest(revision).map_or_else(
        || revision.to_string(),
        |hex| {
            let kept = revision.len() - hex.len() + SHOWN_DIGITS;
            revision[..kept].to_string()
        },
    )
}
