//! The stages of a recovery report and the verdict they give. The verdict reads nothing but them.
use crate::models::{
    DeliveryEvidence, RecoveryRequest, RecoveryStage, RecoveryStageKind, RecoveryStageState,
    RecoveryVerdict,
};

/// What the controller's own object shows about one operation.
pub(super) struct Operation {
    pub(super) accepted: RecoveryStage,
    pub(super) acknowledged: RecoveryStage,
    pub(super) finished: RecoveryStage,
    pub(super) revision: RecoveryStage,
    pub(super) basis: Basis,
}

/// What a workload is judged on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Basis {
    /// The operation finished and applied what it should.
    Applied,
    /// The operation can still change the workload.
    Pending,
    /// The operation did not deliver, or nothing shows that it did.
    NotApplied,
    /// Only a change of the workload itself can show the result. After a lost answer the change can
    /// be someone else's.
    Change { lost: bool },
    /// The operation does not aim at a workload, for this reason.
    NoWorkload(&'static str),
}

impl Basis {
    pub(super) fn of(finished: &RecoveryStage, revision: &RecoveryStage) -> Self {
        let either = |state| finished.state == state || revision.state == state;
        if finished.state == RecoveryStageState::Confirmed
            && revision.state == RecoveryStageState::Confirmed
        {
            Self::Applied
        } else if either(RecoveryStageState::Waiting) && !either(RecoveryStageState::Failed) {
            Self::Pending
        } else {
            Self::NotApplied
        }
    }
}

pub(super) fn stage(
    kind: RecoveryStageKind,
    state: RecoveryStageState,
    message: impl Into<String>,
    evidence: Vec<DeliveryEvidence>,
) -> RecoveryStage {
    RecoveryStage {
        kind,
        state,
        message: message.into(),
        evidence,
    }
}

/// A stage that depends on `previous`, which is not confirmed.
pub(super) fn after(previous: &RecoveryStage, kind: RecoveryStageKind) -> RecoveryStage {
    let (state, message) = if previous.state == RecoveryStageState::Waiting {
        (
            RecoveryStageState::Waiting,
            "This waits for the stage before it.",
        )
    } else {
        (
            RecoveryStageState::Unknown,
            "The stage before it does not establish this.",
        )
    };
    stage(kind, state, message, Vec::new())
}

/// The first two stages of a request that its object does not show, for the reason in `message`.
/// Only a lost answer leaves open whether it was stored. The first stage keeps the evidence, which
/// tells a client that the object was read.
pub(super) fn unshown(
    request: &RecoveryRequest,
    accepted: &'static str,
    message: impl Into<String>,
    evidence: Vec<DeliveryEvidence>,
) -> (RecoveryStage, RecoveryStage) {
    use RecoveryStageKind::{Accepted, Acknowledged};
    use RecoveryStageState::{Confirmed, Unknown};

    if request.submission_unconfirmed {
        let accepted = stage(Accepted, Unknown, message, evidence);
        let acknowledged = after(&accepted, Acknowledged);
        return (accepted, acknowledged);
    }
    (
        stage(Accepted, Confirmed, accepted, evidence.clone()),
        stage(Acknowledged, Unknown, message, evidence),
    )
}

/// The verdict and the message of the stage that decides it.
pub(super) fn conclude(stages: &[RecoveryStage]) -> (RecoveryVerdict, String) {
    let first = |state| stages.iter().find(|stage| stage.state == state);
    let unsettled = stages.iter().find(|stage| {
        matches!(
            stage.state,
            RecoveryStageState::Waiting | RecoveryStageState::Unknown
        )
    });
    let confirmed = |kind| {
        stages
            .iter()
            .find(|stage| stage.kind == kind && stage.state == RecoveryStageState::Confirmed)
    };
    let (verdict, decided_by) = if let Some(stage) = first(RecoveryStageState::Superseded) {
        (RecoveryVerdict::Superseded, Some(stage))
    } else if let Some(stage) = first(RecoveryStageState::Failed) {
        (RecoveryVerdict::NotRecovered, Some(stage))
    } else if let Some(stage) = unsettled {
        let verdict = if stage.state == RecoveryStageState::Waiting {
            RecoveryVerdict::InProgress
        } else {
            RecoveryVerdict::Unknown
        };
        (verdict, Some(stage))
    } else if let Some(stage) = confirmed(RecoveryStageKind::Workload) {
        (RecoveryVerdict::Recovered, Some(stage))
    } else if let Some(stage) = confirmed(RecoveryStageKind::Finished) {
        (RecoveryVerdict::Completed, Some(stage))
    } else {
        (RecoveryVerdict::Unknown, None)
    };
    let mut summary = decided_by.map_or_else(
        || "Nothing shows what the operation did.".to_string(),
        |stage| stage.message.clone(),
    );
    // Workloads that were read and did not change. Without evidence none was meant to.
    let unchanged = stages.iter().find(|stage| {
        stage.kind == RecoveryStageKind::Workload
            && stage.state == RecoveryStageState::NotApplicable
            && !stage.evidence.is_empty()
    });
    if let (RecoveryVerdict::Completed, Some(stage)) = (verdict, unchanged) {
        summary = format!("{summary} {}", stage.message);
    }
    (verdict, summary)
}
