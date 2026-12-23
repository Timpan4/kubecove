//! Text of the controller health panel: `src/features/gitops/controller-health.ts`.

use crate::ui::Tone;
use kubecove_lib::models::{
    GitOpsController, GitOpsControllerInstance, GitOpsControllerState, GitOpsProviderHealth,
    GitOpsProviderState, GitOpsReadOutcome, GitOpsTransitionSource, GitOpsVersionSource,
    HealthAssessment, ResourceFields, ResourceHealth, ResourceSummary,
};

pub fn provider_status(health: &GitOpsProviderHealth) -> String {
    match health.state {
        GitOpsProviderState::NotFound => "Not found".into(),
        GitOpsProviderState::Unreadable => "Not readable".into(),
        GitOpsProviderState::NotInstalled => "Not installed".into(),
        GitOpsProviderState::Ready
        | GitOpsProviderState::Degraded
        | GitOpsProviderState::Incomplete => {
            let controllers = || health.instances.iter().flat_map(|item| &item.controllers);
            let ready = controllers()
                .filter(|controller| controller.state == GitOpsControllerState::Ready)
                .count();
            format!("{ready} of {} ready", controllers().count())
        }
    }
}

pub fn provider_tone(state: GitOpsProviderState) -> Tone {
    match state {
        GitOpsProviderState::Ready => Tone::Success,
        GitOpsProviderState::Degraded => Tone::Error,
        GitOpsProviderState::Incomplete
        | GitOpsProviderState::NotFound
        | GitOpsProviderState::Unreadable => Tone::Warning,
        GitOpsProviderState::NotInstalled => Tone::Neutral,
    }
}

pub fn state(controller: &GitOpsController) -> (&'static str, Tone) {
    match controller.state {
        GitOpsControllerState::Ready => ("Ready", Tone::Success),
        GitOpsControllerState::Degraded => ("Degraded", Tone::Error),
        GitOpsControllerState::ScaledToZero => ("Scaled to zero", Tone::Neutral),
        GitOpsControllerState::Unknown => ("Unknown", Tone::Warning),
    }
}

pub fn replicas(controller: &GitOpsController) -> String {
    format!(
        "{}/{} ready",
        controller.ready_replicas, controller.desired_replicas
    )
}

pub fn version(controller: &GitOpsController) -> String {
    match (&controller.version, controller.version_source) {
        (_, GitOpsVersionSource::DigestOnly) => "Version unknown (digest-only image)".into(),
        (Some(version), GitOpsVersionSource::ImageTag) => format!("{version} (image tag)"),
        (Some(version), _) => format!("{version} (version label)"),
        (None, _) => "Version unknown".into(),
    }
}

/// The first failing container, then the restart count.
pub fn restarts(controller: &GitOpsController) -> String {
    let count = controller.restarts.map_or_else(
        || "Restarts not readable".to_owned(),
        |restarts| {
            format!(
                "{restarts}{} restart{}",
                if controller.pods_partial { "+" } else { "" },
                if restarts == 1 { "" } else { "s" }
            )
        },
    );
    let Some((first, others)) = controller.failing.split_first() else {
        return count;
    };
    let more = if others.is_empty() {
        String::new()
    } else {
        format!(", {} more failing", others.len())
    };
    format!("{}: {}{more}, {count}", first.container, first.reason)
}

pub fn transition(controller: &GitOpsController, time: Option<String>) -> String {
    let Some(time) = time else {
        return "Last transition unknown".into();
    };
    let subject = match controller.last_transition_source {
        Some(GitOpsTransitionSource::PodReady) => "Pod readiness",
        _ => "Availability",
    };
    format!("{subject} changed {time}")
}

/// `transition` is the row's [`transition`] text.
pub fn label(controller: &GitOpsController, transition: String) -> String {
    [
        format!(
            "Open {} {} in {}",
            controller.kind, controller.name, controller.namespace
        ),
        state(controller).0.to_owned(),
        replicas(controller),
        version(controller),
        restarts(controller),
        transition,
        controller.component.clone(),
    ]
    .join(" · ")
}

/// The provider's explanation, or `None` when the ready count already says it all.
pub fn provider_detail(health: &GitOpsProviderHealth) -> Option<&str> {
    let complete = health.state == GitOpsProviderState::Ready && health.read_gaps.is_empty();
    (!complete).then_some(health.detail.as_str())
}

pub fn instance_title(instance: &GitOpsControllerInstance) -> String {
    [
        Some(instance.namespace.as_str()),
        instance
            .instance
            .as_deref()
            .filter(|name| *name != instance.namespace),
        instance.core.then_some("Argo CD Core"),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" · ")
}

fn note(label: &str, values: &[String]) -> Option<String> {
    (!values.is_empty()).then(|| format!("{label}: {}", values.join(", ")))
}

pub fn instance_notes(instance: &GitOpsControllerInstance) -> Vec<String> {
    let names = |expected: bool| -> Vec<String> {
        instance
            .absent
            .iter()
            .filter(|item| item.expected == expected)
            .map(|item| item.component.clone())
            .collect()
    };
    [
        note("Expected but not found", &names(true)),
        note("Not found, optional", &names(false)),
    ]
    .into_iter()
    .flatten()
    .collect()
}

pub fn provider_notes(health: &GitOpsProviderHealth) -> Vec<String> {
    let served: Vec<String> = health
        .served_apis
        .iter()
        .map(|api| format!("{} {}", api.kind, api.versions.join("/")))
        .collect();
    let gaps = health.read_gaps.iter().map(|gap| {
        let outcome = match gap.outcome {
            GitOpsReadOutcome::Denied => "Denied",
            GitOpsReadOutcome::Failed => "Failed",
        };
        let namespace = gap.namespace.as_deref().unwrap_or("all namespaces");
        format!("{outcome}: {} in {namespace}", gap.permission)
    });
    [
        note("Served APIs", &served),
        note("CRDs not served", &health.missing_kinds),
        note("API discovery did not answer for", &health.unknown_kinds),
    ]
    .into_iter()
    .flatten()
    .chain(gaps)
    .collect()
}

pub fn gap_summary(health: &GitOpsProviderHealth) -> Option<String> {
    let count = health.read_gaps.len();
    (count > 0).then(|| {
        format!(
            "{count} read{} denied or failed",
            if count == 1 { "" } else { "s" }
        )
    })
}

/// The workload the existing resource details open.
pub fn resource(controller: &GitOpsController, cluster: &str) -> ResourceSummary {
    let plural = if controller.kind == "Deployment" {
        "deployments"
    } else {
        "statefulsets"
    };
    ResourceSummary::from(ResourceFields {
        kind: controller.kind.clone(),
        cluster: cluster.to_owned(),
        name: controller.name.clone(),
        namespace: Some(controller.namespace.clone()),
        age: "-".into(),
        api_version: Some("apps/v1".into()),
        group: Some("apps".into()),
        version: Some("v1".into()),
        plural: Some(plural.into()),
        namespaced: Some(true),
        dynamic: None,
        health: match controller.state {
            GitOpsControllerState::Ready => ResourceHealth::Healthy,
            GitOpsControllerState::Degraded => ResourceHealth::Degraded,
            GitOpsControllerState::ScaledToZero | GitOpsControllerState::Unknown => {
                ResourceHealth::Unknown
            }
        },
        health_assessment: HealthAssessment::default(),
        created_at: None,
        status: None,
        ready: Some(format!(
            "{}/{}",
            controller.ready_replicas, controller.desired_replicas
        )),
        restarts: None,
        owner_ref: None,
        uid: controller.uid.clone(),
        controller_owner: None,
        argo_app: None,
        helm_release: None,
        git_ops_ownership_partial: false,
        git_ops_owner: None,
        printer: None,
    })
}
