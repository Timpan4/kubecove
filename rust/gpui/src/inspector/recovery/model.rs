//! What the recovery panel knows and says. It repeats the report's own claims and adds none: an
//! accepted request, a finished operation and a recovered workload stay separate lines.

use crate::ui::Tone;
use kubecove_lib::models::{
    AppError, DeliveryObjectRef, DeliveryRollout, DeliveryWorkload, RecoveryAction, RecoveryReport,
    RecoveryStageKind, RecoveryStageState, RecoveryVerdict,
};

/// What is known about one submission.
pub(super) enum Observation {
    /// Accepted. Reads repeat until a report settles it. `read_error` is the last failed read.
    Watching {
        report: Option<Box<RecoveryReport>>,
        read_error: Option<String>,
    },
    Settled(Box<RecoveryReport>),
    /// Accepted, but the state before the write could not be read, so nothing can be compared.
    NoEvidence(String),
    /// The submission's result never arrived. Reads continue until a report finds the request, and
    /// `report` is the last one that did not. A report can also show an operation with the same
    /// settings without knowing whose it is, which finds nothing.
    Unconfirmed {
        message: String,
        report: Option<Box<RecoveryReport>>,
        /// Whether a read that started late enough did not find it.
        checked: bool,
        /// The last failed read.
        read_error: Option<String>,
    },
}

/// Whether the report shows that the request was stored. Only the controller can: a workload that
/// changed after a lost resource action can be someone else's change.
pub(super) fn stored(report: &RecoveryReport) -> bool {
    report.stages.iter().any(|stage| {
        stage.kind == RecoveryStageKind::Accepted && stage.state == RecoveryStageState::Confirmed
    })
}

/// Whether the report shows that nothing of this request still waits or runs. Without evidence the
/// controller could not be read. The workload stage does not count, because it can wait forever.
fn rules_out(report: &RecoveryReport) -> bool {
    let stage = |kind| report.stages.iter().find(|stage| stage.kind == kind);
    let read = stage(RecoveryStageKind::Accepted).is_some_and(|stage| {
        stage.state == RecoveryStageState::NotApplicable || !stage.evidence.is_empty()
    });
    let waits = stage(RecoveryStageKind::Finished)
        .is_some_and(|stage| stage.state == RecoveryStageState::Waiting);
    read && !waits
}

/// The operation an Argo CD report found, which later reads send so that a newer operation is
/// reported as superseding it. A Flux request brings its own token.
pub(super) fn operation_token(action: RecoveryAction, report: &RecoveryReport) -> Option<String> {
    if !matches!(
        action,
        RecoveryAction::ArgoSync | RecoveryAction::ArgoRetry | RecoveryAction::ArgoRollback
    ) {
        return None;
    }
    report
        .stages
        .iter()
        .find(|stage| {
            stage.kind == RecoveryStageKind::Acknowledged
                && stage.state == RecoveryStageState::Confirmed
        })?
        .evidence
        .iter()
        .find(|evidence| evidence.field == "status.operationState.startedAt")?
        .recorded_at
        .clone()
}

pub(super) fn is_flux(action: RecoveryAction) -> bool {
    matches!(
        action,
        RecoveryAction::FluxReconcile | RecoveryAction::FluxSuspend | RecoveryAction::FluxResume
    )
}

/// Reads stop here. Only a failed Argo CD operation is final: a crashing Pod starts again within
/// minutes, and Flux tries again.
fn settled(report: &RecoveryReport) -> bool {
    match report.verdict {
        RecoveryVerdict::Recovered | RecoveryVerdict::Completed | RecoveryVerdict::Superseded => {
            true
        }
        RecoveryVerdict::NotRecovered => {
            report.controller.kind == "Application"
                && report.stages.iter().any(|stage| {
                    stage.state == RecoveryStageState::Failed
                        && matches!(
                            stage.kind,
                            RecoveryStageKind::Finished | RecoveryStageKind::Revision
                        )
                })
        }
        RecoveryVerdict::InProgress | RecoveryVerdict::Unknown => false,
    }
}

impl Observation {
    pub(super) fn started() -> Self {
        Self::Watching {
            report: None,
            read_error: None,
        }
    }

    pub(super) fn unconfirmed(message: String) -> Self {
        Self::Unconfirmed {
            message,
            report: None,
            checked: false,
            read_error: None,
        }
    }

    /// Applies one read. A failed read keeps the last report and never settles the operation, and
    /// an unconfirmed request counts as accepted only once a report found it. `late` is whether the
    /// read started when the request must have arrived.
    pub(super) fn apply(&mut self, read: Result<RecoveryReport, AppError>, late: bool) {
        if self.is_unconfirmed() && read.as_ref().is_ok_and(stored) {
            *self = Self::started();
        }
        let (report, read_error) = match self {
            Self::Watching { report, read_error } => (report, read_error),
            Self::Unconfirmed {
                report,
                checked,
                read_error,
                ..
            } => {
                match read {
                    Ok(next) => {
                        *checked |= late && rules_out(&next);
                        *report = Some(Box::new(next));
                        *read_error = None;
                    }
                    Err(error) => *read_error = Some(error.message),
                }
                return;
            }
            Self::Settled(_) | Self::NoEvidence(_) => return,
        };
        match read {
            Err(error) => *read_error = Some(error.message),
            Ok(next) if settled(&next) => *self = Self::Settled(Box::new(next)),
            Ok(next) => {
                *report = Some(Box::new(next));
                *read_error = None;
            }
        }
    }

    /// Reads an operation that had failed again, keeping its last report on screen.
    pub(super) fn recheck(&mut self) {
        if let Self::Settled(report) = self
            && report.verdict == RecoveryVerdict::NotRecovered
        {
            *self = Self::Watching {
                report: Some(report.clone()),
                read_error: None,
            };
        }
    }

    /// Whether reading the report again can change it.
    pub(super) fn checkable(&self) -> bool {
        match self {
            Self::Watching { .. } => true,
            Self::Settled(report) => report.verdict == RecoveryVerdict::NotRecovered,
            Self::NoEvidence(_) | Self::Unconfirmed { .. } => false,
        }
    }

    /// Whether the reads go on although the last report shows a failure.
    pub(super) fn still_failing(&self) -> bool {
        self.watching()
            && self
                .report()
                .is_some_and(|report| report.verdict == RecoveryVerdict::NotRecovered)
    }

    pub(super) fn watching(&self) -> bool {
        matches!(self, Self::Watching { .. })
    }

    /// Whether a read on its own can still change what is known.
    pub(super) fn reading(&self) -> bool {
        match self {
            Self::Watching { .. } => true,
            Self::Unconfirmed {
                checked, report, ..
            } => !checked || !report.as_deref().is_some_and(settled),
            Self::Settled(_) | Self::NoEvidence(_) => false,
        }
    }

    pub(super) fn is_unconfirmed(&self) -> bool {
        matches!(self, Self::Unconfirmed { .. })
    }

    /// Whether the request can still arrive, so another submission could repeat it.
    pub(super) fn blocks(&self) -> bool {
        matches!(self, Self::Unconfirmed { checked: false, .. })
    }

    /// Why the result of the submission is not known.
    pub(super) fn lost_answer(&self) -> Option<&str> {
        match self {
            Self::Unconfirmed { message, .. } => Some(message),
            _ => None,
        }
    }

    pub(super) fn report(&self) -> Option<&RecoveryReport> {
        match self {
            Self::Watching { report, .. } | Self::Unconfirmed { report, .. } => report.as_deref(),
            Self::Settled(report) => Some(report),
            Self::NoEvidence(_) => None,
        }
    }

    pub(super) fn badge(&self) -> (Tone, &'static str) {
        match self {
            Self::NoEvidence(_) => (Tone::Neutral, "Not observed"),
            Self::Unconfirmed { .. } => (Tone::Warning, "Unconfirmed"),
            Self::Watching { report: None, .. } => (Tone::Neutral, "In progress"),
            Self::Watching {
                report: Some(report),
                ..
            }
            | Self::Settled(report) => verdict(report.verdict),
        }
    }

    pub(super) fn summary(&self) -> String {
        match self {
            Self::Watching { report: None, .. } => {
                "Request accepted. Waiting for the controller.".into()
            }
            Self::Watching {
                report: Some(report),
                ..
            }
            | Self::Unconfirmed {
                report: Some(report),
                ..
            }
            | Self::Settled(report) => report.summary.clone(),
            Self::NoEvidence(error) => format!(
                "Request accepted. The state before it could not be read, so its result is not known. {error}"
            ),
            Self::Unconfirmed { report: None, .. } => {
                "No report has shown the operation yet.".into()
            }
        }
    }

    pub(super) fn read_error(&self) -> Option<&str> {
        match self {
            Self::Watching { read_error, .. } | Self::Unconfirmed { read_error, .. } => {
                read_error.as_deref()
            }
            Self::Settled(_) | Self::NoEvidence(_) => None,
        }
    }

    /// Records how a read of the provider's own state ended while the answer is lost.
    pub(super) fn state_read(&mut self, failure: Option<String>) {
        if let Self::Unconfirmed { read_error, .. } = self {
            *read_error = failure;
        }
    }
}

/// Names the operation a result belongs to, as its button does.
pub(super) fn operation_name(action: RecoveryAction) -> &'static str {
    match action {
        RecoveryAction::ArgoSync => "Sync",
        RecoveryAction::ArgoRetry => "Retry recorded sync",
        RecoveryAction::ArgoRollback => "Rollback",
        RecoveryAction::ArgoTerminate => "Terminate operation",
        RecoveryAction::ArgoResourceAction => "Resource action",
        RecoveryAction::FluxReconcile => "Reconcile now",
        RecoveryAction::FluxSuspend => "Suspend",
        RecoveryAction::FluxResume => "Resume",
    }
}

/// Why nothing can be submitted while [`Observation::blocks`]. Kubernetes stores a Flux request.
pub(in crate::inspector) fn waiting(action: RecoveryAction) -> &'static str {
    match action {
        RecoveryAction::ArgoSync
        | RecoveryAction::ArgoRetry
        | RecoveryAction::ArgoRollback
        | RecoveryAction::ArgoTerminate
        | RecoveryAction::ArgoResourceAction => {
            "Waiting to see whether Argo CD stored the operation."
        }
        RecoveryAction::FluxReconcile
        | RecoveryAction::FluxSuspend
        | RecoveryAction::FluxResume => "Waiting to see whether Kubernetes stored the request.",
    }
}

fn verdict(verdict: RecoveryVerdict) -> (Tone, &'static str) {
    match verdict {
        RecoveryVerdict::Recovered => (Tone::Success, "Recovered"),
        RecoveryVerdict::Completed => (Tone::Success, "Completed"),
        RecoveryVerdict::InProgress => (Tone::Neutral, "In progress"),
        RecoveryVerdict::NotRecovered => (Tone::Error, "Still failing"),
        RecoveryVerdict::Superseded => (Tone::Warning, "Superseded"),
        RecoveryVerdict::Unknown => (Tone::Neutral, "Not established"),
    }
}

pub(super) fn stage_label(kind: RecoveryStageKind) -> &'static str {
    match kind {
        RecoveryStageKind::Accepted => "Request accepted",
        RecoveryStageKind::Acknowledged => "Picked up by the controller",
        RecoveryStageKind::Finished => "Operation finished",
        RecoveryStageKind::Revision => "Revision applied",
        RecoveryStageKind::Workload => "Workload recovered",
    }
}

pub(super) fn state_label(state: RecoveryStageState) -> &'static str {
    match state {
        RecoveryStageState::Confirmed => "Confirmed",
        RecoveryStageState::Waiting => "Waiting",
        RecoveryStageState::Failed => "Failed",
        RecoveryStageState::Superseded => "Superseded",
        RecoveryStageState::Unknown => "Unknown",
        RecoveryStageState::NotApplicable => "Not applicable",
    }
}

pub(super) fn object_label(object: &DeliveryObjectRef) -> String {
    match &object.namespace {
        Some(namespace) => format!("{} {namespace}/{}", object.kind, object.name),
        None => format!("{} {}", object.kind, object.name),
    }
}

pub(super) fn workload_label(workload: &DeliveryWorkload) -> String {
    let ready = workload.pods.iter().filter(|pod| pod.ready).count();
    let rollout = match workload.rollout {
        DeliveryRollout::Complete => "rollout complete",
        DeliveryRollout::Progressing => "rollout progressing",
        DeliveryRollout::Failed => "rollout failed",
        DeliveryRollout::Unknown => "rollout unknown",
    };
    format!(
        "{}: {ready} of {}{} Pods ready, {rollout}",
        object_label(&workload.object),
        workload.pods.len(),
        if workload.pods_truncated {
            " listed"
        } else {
            ""
        }
    )
}
