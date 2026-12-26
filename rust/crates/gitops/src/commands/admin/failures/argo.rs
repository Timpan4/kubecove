//! Argo CD: groups by repository, destination and controller.
use super::controllers::{cause, id, outages};
use super::{Groups, affect, waiting};
use crate::commands::admin::argo::application::{Application, IN_CLUSTER, Report, Shared};
use crate::commands::admin::argo::applications;
use crate::commands::admin::lists::Listed;
use crate::models::{
    GitOpsAffectedConsumer, GitOpsAffectedState, GitOpsCauseKind, GitOpsControllerInstance,
    GitOpsFailureCause, GitOpsIndependentFailure, GitOpsProvider,
};

const ARGO: GitOpsProvider = GitOpsProvider::Argo;

pub(super) fn collect(
    cluster: &str,
    listed: &[Listed],
    instances: &[GitOpsControllerInstance],
    groups: &mut Groups,
    independent: &mut Vec<GitOpsIndependentFailure>,
) {
    let apps = applications(cluster, listed);
    let mut homes: Vec<String> = instances
        .iter()
        .map(|instance| instance.namespace.clone())
        .collect();
    homes.sort_unstable();
    homes.dedup();
    for instance in instances {
        for outage in outages(cluster, instance) {
            let (kind, result) = match outage.component.as_str() {
                "application-controller" => (
                    "Application",
                    "Argo CD does not compare or sync these Applications",
                ),
                "repo-server" => ("Application", "Argo CD cannot render these Applications"),
                "applicationset-controller" => (
                    "ApplicationSet",
                    "Argo CD does not update what these ApplicationSets generate",
                ),
                _ => continue,
            };
            let group = groups.cause(
                id(ARGO, &outage.namespace, &outage.component),
                cause(
                    ARGO,
                    &outage.namespace,
                    &outage.component,
                    outage.object.clone(),
                ),
                outage.message(result),
                outage.since.clone(),
            );
            for app in apps.iter().filter(|app| {
                app.object.kind == kind && home(app, &homes) == Some(instance.namespace.as_str())
            }) {
                affect(group, waiting(&app.object, app.project.as_ref()));
            }
        }
    }

    let mut reports: Vec<(&Application, &Shared, &Report)> = apps
        .iter()
        .flat_map(|app| {
            app.shared
                .iter()
                .map(move |(shared, report)| (app, shared, report))
        })
        .collect();
    // The oldest report describes the group. One without a time says the least.
    reports.sort_by_key(|(_, _, report)| (report.since.is_none(), report.since.clone()));
    for (app, shared, report) in reports {
        let consumer = GitOpsAffectedConsumer {
            object: app.object.clone(),
            project: app.project.clone(),
            state: GitOpsAffectedState::Failing,
            message: Some(report.message.clone()),
            since: report.since.clone(),
            via: None,
        };
        let (id, cause, message) = match shared {
            Shared::Repository(address) => (
                format!("argo:repository:{}", address.key),
                named(GitOpsCauseKind::Repository, &address.shown),
                report.message.clone(),
            ),
            Shared::Destination(label) => {
                let label = if label == "in-cluster" {
                    IN_CLUSTER
                } else {
                    label.as_str()
                };
                (
                    format!("argo:destination:{label}"),
                    named(GitOpsCauseKind::Destination, label),
                    report.message.clone(),
                )
            }
            Shared::Renderer => {
                // Several instances and an Application outside all of them: its own is not known.
                let Some(home) = home(app, &homes) else {
                    independent.push(failure(app, report));
                    continue;
                };
                (
                    id(ARGO, home, "repo-server"),
                    cause(ARGO, home, "repo-server", None),
                    format!(
                        "repo-server in {home} does not answer, so Argo CD cannot render these Applications."
                    ),
                )
            }
        };
        affect(
            groups.cause(id, cause, message, report.since.clone()),
            consumer,
        );
    }

    independent.extend(
        apps.iter()
            .filter_map(|app| Some(failure(app, app.own.as_ref()?))),
    );
}

/// The namespace of the instance that owns `app`. The only instance owns all that name no other.
fn home<'a>(app: &Application, homes: &'a [String]) -> Option<&'a str> {
    app.instance(homes).or(match homes {
        [only] if app.controller.is_none() => Some(only.as_str()),
        _ => None,
    })
}

fn named(kind: GitOpsCauseKind, label: &str) -> GitOpsFailureCause {
    GitOpsFailureCause {
        provider: ARGO,
        kind,
        label: label.to_owned(),
        object: None,
    }
}

fn failure(app: &Application, report: &Report) -> GitOpsIndependentFailure {
    GitOpsIndependentFailure {
        provider: ARGO,
        object: app.object.clone(),
        project: app.project.clone(),
        message: report.message.clone(),
        since: report.since.clone(),
    }
}
