//! "Terminate operation" stops the operation that runs now. It is the only operation that starts a
//! review while another one is in progress.
use super::observed::Availability;
use super::outcomes::operation_running;
use super::review_panel::Facts;
use kubecove_lib::models::{ArgoActiveOperation, ArgoApplicationInspector};

pub(super) fn availability(
    snapshot: &ArgoApplicationInspector,
    busy: bool,
    unavailable: Option<&str>,
) -> Availability {
    if !operation_running(snapshot) {
        return Availability::Hidden;
    }
    if snapshot.transport != "connected" {
        return Availability::Disabled(Some(
            "Terminating an operation needs a connected Argo CD profile.".into(),
        ));
    }
    if let Some(reason) = unavailable {
        return Availability::Disabled(Some(reason.to_owned()));
    }
    if busy {
        return Availability::Disabled(None);
    }
    Availability::Enabled
}

pub(super) fn facts(active: &ArgoActiveOperation) -> Facts {
    let mut rows = vec![
        ("Started".into(), active.started_at.clone()),
        ("Phase".into(), active.phase.clone()),
    ];
    if let Some(revision) = &active.revision {
        rows.push(("Revision".into(), revision.clone()));
    }
    if let Some(user) = &active.initiated_by {
        rows.push(("Started by".into(), user.clone()));
    }
    Facts {
        section: "Operation to terminate",
        rows,
        note: "Argo CD stops this operation. Resources it already applied may remain in the cluster.",
    }
}
