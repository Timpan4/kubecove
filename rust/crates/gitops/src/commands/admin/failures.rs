//! Groups failures by the repository, destination, source or controller that causes them.
//!
//! A group holds only objects that report its cause, or that a stopped controller or failed source
//! provably holds back. Any other failure is listed on its own, also while a group holds its object.
mod argo;
mod controllers;
mod flux;

#[cfg(test)]
mod tests;

use super::lists::{Listed, list};
use super::read_at;
use crate::commands::controllers::controller_health;
use crate::models::{
    AppError, DeliveryObjectRef, GitOpsAffectedConsumer, GitOpsAffectedState, GitOpsCauseKind,
    GitOpsFailureCause, GitOpsFailureGroup, GitOpsHiddenObjects, GitOpsProvider, GitOpsReadGap,
    GitOpsReadOutcome, GitOpsSharedFailures,
};
use kube::Client;
use std::cmp::Reverse;
use std::collections::BTreeMap;

const ARGO: &str = "argoproj.io";
const SOURCE: &str = "source.toolkit.fluxcd.io";
const KUSTOMIZE: &str = "kustomize.toolkit.fluxcd.io";
const HELM: &str = "helm.toolkit.fluxcd.io";
/// The kinds that can be affected, then the sources Flux reads.
const KINDS: [(&str, &str); 9] = [
    (ARGO, "Application"),
    (ARGO, "ApplicationSet"),
    (KUSTOMIZE, "Kustomization"),
    (HELM, "HelmRelease"),
    (SOURCE, "GitRepository"),
    (SOURCE, "OCIRepository"),
    (SOURCE, "HelmRepository"),
    (SOURCE, "HelmChart"),
    (SOURCE, "Bucket"),
];

pub(super) async fn read(
    client: &Client,
    cluster: String,
    namespaces: Vec<String>,
) -> Result<GitOpsSharedFailures, AppError> {
    let (health, (listed, discovery)) = futures_util::try_join!(
        controller_health(client, cluster.clone(), namespaces.clone()),
        list(client, &KINDS, &namespaces),
    )?;
    let mut groups = Groups::default();
    let mut independent = Vec::new();
    for provider in &health.providers {
        match provider.provider {
            GitOpsProvider::Argo => argo::collect(
                &cluster,
                &listed,
                &provider.instances,
                &mut groups,
                &mut independent,
            ),
            GitOpsProvider::Flux => flux::collect(
                &cluster,
                &listed,
                &provider.instances,
                &mut groups,
                &mut independent,
            ),
        }
    }
    let hidden = |provider| hidden(provider, &listed, &discovery);
    let (argo_hidden, flux_hidden) = (hidden(GitOpsProvider::Argo), hidden(GitOpsProvider::Flux));
    let mut groups: Vec<_> = groups.0.into_values().collect();
    for group in &mut groups {
        group.hidden = match group.cause.provider {
            GitOpsProvider::Argo => argo_hidden.clone(),
            GitOpsProvider::Flux => flux_hidden.clone(),
        };
    }
    // The map gave them in the order of their IDs, which a stable sort keeps between equals.
    groups.sort_by_key(|group| {
        (
            group.cause.kind != GitOpsCauseKind::Controller,
            Reverse(group.affected.len()),
        )
    });
    let mut read_gaps: Vec<GitOpsReadGap> = Vec::new();
    // Without the workloads a stopped controller is not seen. Other gaps of the controller panel,
    // such as Pods, hide nothing here.
    let workloads = health
        .providers
        .into_iter()
        .flat_map(|provider| provider.read_gaps)
        .filter(|gap| {
            gap.permission.contains("deployments.apps")
                || gap.permission.contains("statefulsets.apps")
        });
    for gap in discovery
        .into_iter()
        .chain(listed.into_iter().flat_map(|listed| listed.gaps))
        .chain(workloads)
    {
        if !read_gaps.contains(&gap) {
            read_gaps.push(gap);
        }
    }
    Ok(GitOpsSharedFailures {
        cluster,
        read_at: read_at(),
        groups,
        independent,
        complete: read_gaps.is_empty(),
        read_gaps,
    })
}

/// Set when consumers of `provider` may be missing. Kubernetes gives no number for them.
fn hidden(
    provider: GitOpsProvider,
    listed: &[Listed],
    discovery: &[GitOpsReadGap],
) -> Option<GitOpsHiddenObjects> {
    let (kinds, groups): ([&str; 2], &[&str]) = match provider {
        GitOpsProvider::Argo => (["Application", "ApplicationSet"], &[ARGO]),
        GitOpsProvider::Flux => (["Kustomization", "HelmRelease"], &[KUSTOMIZE, HELM]),
    };
    let mut gaps = listed
        .iter()
        .filter(|listed| kinds.contains(&listed.kind.as_str()))
        .flat_map(|listed| &listed.gaps)
        .chain(
            discovery
                .iter()
                .filter(|gap| groups.iter().any(|group| gap.permission.contains(group))),
        )
        .peekable();
    gaps.peek()?;
    let message = if gaps.any(|gap| gap.outcome == GitOpsReadOutcome::Denied) {
        "More consumers may exist in namespaces you may not read."
    } else {
        "More consumers may exist, because not everything could be read."
    };
    Some(GitOpsHiddenObjects {
        count: None,
        message: message.into(),
    })
}

/// The groups by ID.
#[derive(Default)]
struct Groups(BTreeMap<String, GitOpsFailureGroup>);

impl Groups {
    /// The group of a cause. The first message stays, so a caller adds the oldest report first.
    fn cause(
        &mut self,
        id: String,
        cause: GitOpsFailureCause,
        message: String,
        since: Option<String>,
    ) -> &mut GitOpsFailureGroup {
        self.0
            .entry(id.clone())
            .or_insert_with(|| GitOpsFailureGroup {
                id,
                cause,
                message,
                since,
                affected: Vec::new(),
                hidden: None,
            })
    }
}

/// Adds an object once. What it reports itself replaces that it only waits.
fn affect(group: &mut GitOpsFailureGroup, consumer: GitOpsAffectedConsumer) {
    match group
        .affected
        .iter_mut()
        .find(|known| known.object == consumer.object)
    {
        Some(known) if known.state == GitOpsAffectedState::Waiting => *known = consumer,
        Some(_) => {}
        None => group.affected.push(consumer),
    }
}

fn waiting(object: &DeliveryObjectRef, project: Option<&String>) -> GitOpsAffectedConsumer {
    GitOpsAffectedConsumer {
        object: object.clone(),
        project: project.cloned(),
        state: GitOpsAffectedState::Waiting,
        message: None,
        since: None,
        via: None,
    }
}
