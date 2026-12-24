//! "Retry recorded sync" submits the settings of the last sync that Argo CD recorded. It is not
//! "Retry operation", which reviews a refused request again.
use super::observed::Availability;
use super::outcomes::operation_active;
use super::review_panel::{Facts, enabled};
use kubecove_lib::models::{ArgoApplicationInspector, ArgoRecordedSync, ArgoRecordedSyncResource};

pub(super) fn availability(
    snapshot: &ArgoApplicationInspector,
    busy: bool,
    unavailable: Option<&str>,
) -> Availability {
    let recorded = snapshot
        .operation_state
        .as_ref()
        .and_then(|state| state.pointer("/operation/sync"))
        .is_some_and(|sync| !sync.is_null());
    // While an operation runs, Terminate operation takes its place.
    if !recorded || operation_active(snapshot) {
        return Availability::Hidden;
    }
    if let Some(reason) = unavailable {
        return Availability::Disabled(Some(reason.to_owned()));
    }
    if busy {
        return Availability::Disabled(None);
    }
    Availability::Enabled
}

/// One revision per source, empty for a source whose revision is not a full commit. A branch or a
/// short commit never equals what Argo CD reports as applied.
pub(super) fn resolved_revisions(revision: Option<&str>, revisions: &[String]) -> Vec<String> {
    let named: Vec<&str> = if revisions.is_empty() {
        revision.into_iter().collect()
    } else {
        revisions.iter().map(String::as_str).collect()
    };
    let resolved: Vec<String> = named
        .into_iter()
        .map(|revision| {
            let commit = matches!(revision.len(), 40 | 64)
                && revision.bytes().all(|byte| byte.is_ascii_hexdigit());
            if commit {
                revision.to_owned()
            } else {
                String::new()
            }
        })
        .collect();
    if resolved.iter().all(String::is_empty) {
        return Vec::new();
    }
    resolved
}

pub(super) fn facts(recorded: &ArgoRecordedSync) -> Facts {
    let mut facts = vec![
        ("Started".into(), recorded.started_at.clone()),
        ("Result".into(), recorded.phase.clone()),
    ];
    if let Some(message) = &recorded.message {
        facts.push(("Message".into(), message.clone()));
    }
    if let Some(user) = &recorded.initiated_by {
        facts.push(("Started by".into(), user.clone()));
    }
    let revision = if recorded.revisions.is_empty() {
        recorded
            .revision
            .clone()
            .unwrap_or_else(|| "Application target".into())
    } else {
        recorded.revisions.join(", ")
    };
    facts.extend([
        ("Revision".into(), revision),
        ("Prune".into(), enabled(recorded.prune)),
        ("Dry run".into(), enabled(recorded.dry_run)),
        ("Force".into(), enabled(recorded.force)),
    ]);
    if recorded.skips_hooks {
        facts.push(("Hooks".into(), "Skipped".into()));
    }
    facts.extend([
        (
            "Sync options".into(),
            if recorded.sync_options.is_empty() {
                "None".into()
            } else {
                recorded.sync_options.join(", ")
            },
        ),
        (
            "Resources".into(),
            if recorded.resources.is_empty() {
                "All resources".into()
            } else {
                recorded
                    .resources
                    .iter()
                    .map(resource_label)
                    .collect::<Vec<_>>()
                    .join(", ")
            },
        ),
    ]);
    Facts {
        section: "Recorded sync settings",
        rows: facts,
        note: "Argo CD runs the recorded sync again with exactly these settings. Choices under Sync options do not apply.",
    }
}

fn resource_label(resource: &ArgoRecordedSyncResource) -> String {
    super::review_panel::object_label(
        resource.kind.as_deref(),
        resource.namespace.as_deref(),
        resource.name.as_deref(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    // Failure mode: a branch or short commit sent as the intended revision, which the report can
    // never confirm, or a dropped source that shifts the ones after it.
    #[test]
    fn only_full_commits_are_intended_revisions() {
        let commit = "9b7e4d2c81f05a3e6d9c2b1a0f8e7d6c5b4a3921";
        assert_eq!(resolved_revisions(Some(commit), &[]), [commit]);
        assert!(resolved_revisions(Some("main"), &[]).is_empty());
        assert!(resolved_revisions(None, &[]).is_empty());
        assert_eq!(
            resolved_revisions(None, &["1.4.2".into(), commit.into()]),
            ["", commit]
        );
    }
}
