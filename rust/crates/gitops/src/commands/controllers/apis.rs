//! Served API versions, and the cluster-wide reads the `GitOps` views need.

use super::catalog::{self, KnownKind};
use crate::models::{AppError, GitOpsReadGap, GitOpsReadOutcome, GitOpsServedApi};
use k8s_openapi::api::authorization::v1::{
    ResourceAttributes, SelfSubjectAccessReview, SelfSubjectAccessReviewSpec,
};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::APIGroup;
use kube::{
    Client,
    api::{Api, PostParams},
};
use kubecove_kube::commands::list_projection::bounded_join_all;
use std::collections::BTreeMap;

/// The `GitOps` pages list and watch each kind and open single objects.
const VERBS: [&str; 3] = ["list", "watch", "get"];

/// The versions each `(group, kind)` is served at, preferred first.
#[derive(Default)]
pub(super) struct ServedKinds {
    versions: BTreeMap<(String, String), Vec<String>>,
    /// Each `(group, version)` that did not answer.
    unavailable: Vec<(String, String)>,
}

/// One provider's known kinds, split by what discovery showed.
#[derive(Default)]
pub(super) struct ProviderApis {
    pub served: Vec<GitOpsServedApi>,
    pub missing: Vec<String>,
    pub unknown: Vec<String>,
}

fn version_order(group: &APIGroup) -> Vec<String> {
    let preferred = group
        .preferred_version
        .as_ref()
        .map(|version| version.version.clone());
    let others = group
        .versions
        .iter()
        .map(|version| version.version.clone())
        .filter(|version| Some(version) != preferred.as_ref());
    preferred.iter().cloned().chain(others).collect()
}

/// Reads the known groups only: a walk of every group fails on clusters with
/// a broken aggregated API.
pub(super) async fn served_kinds(client: &Client, limit: usize) -> Result<ServedKinds, AppError> {
    let known: Vec<KnownKind> = catalog::PROVIDERS
        .into_iter()
        .flat_map(catalog::known_kinds)
        .collect();
    let groups = client.list_api_groups().await?.groups;
    let versions: Vec<(String, String)> = groups
        .iter()
        .filter(|group| known.iter().any(|kind| kind.group == group.name))
        .flat_map(|group| {
            version_order(group)
                .into_iter()
                .map(|version| (group.name.clone(), version))
        })
        .collect();
    let reads: Vec<_> = versions
        .into_iter()
        .map(|(group, version)| async move {
            let resources = client
                .list_api_group_resources(&format!("{group}/{version}"))
                .await;
            (group, version, resources)
        })
        .collect();
    let mut served = ServedKinds::default();
    for (group, version, resources) in bounded_join_all(reads, limit).await {
        let Ok(resources) = resources else {
            served.unavailable.push((group, version));
            continue;
        };
        for resource in resources.resources {
            // `applications/status` reports the parent's kind.
            if resource.name.contains('/') {
                continue;
            }
            let versions = served
                .versions
                .entry((group.clone(), resource.kind))
                .or_default();
            if !versions.contains(&version) {
                versions.push(version.clone());
            }
        }
    }
    Ok(served)
}

/// Sorts `kinds` into served, missing and unknown. `discovered` is `None` when
/// the group list itself failed.
pub(super) fn provider_apis(discovered: Option<&ServedKinds>, kinds: &[KnownKind]) -> ProviderApis {
    let mut apis = ProviderApis::default();
    for kind in kinds {
        let versions = discovered.and_then(|served| {
            served
                .versions
                .get(&(kind.group.to_owned(), kind.kind.to_owned()))
        });
        if let Some(versions) = versions {
            apis.served.push(GitOpsServedApi {
                group: kind.group.to_owned(),
                kind: kind.kind.to_owned(),
                versions: versions.clone(),
            });
        } else if discovered.is_some_and(|served| {
            !served
                .unavailable
                .iter()
                .any(|(group, _)| group == kind.group)
        }) {
            apis.missing.push(kind.kind.to_owned());
        } else {
            apis.unknown.push(kind.kind.to_owned());
        }
    }
    // A kind served at one version hides that another version of its group did not answer.
    for (group, version) in discovered.iter().flat_map(|served| &served.unavailable) {
        if apis.served.iter().any(|api| api.group == *group) {
            apis.unknown.push(format!("{group}/{version}"));
        }
    }
    apis
}

/// Asks the API server whether the user may read each served kind in every
/// namespace, as the `GitOps` lists do.
pub(super) async fn read_gaps(
    client: &Client,
    kinds: &[KnownKind],
    served: &[GitOpsServedApi],
    limit: usize,
) -> Vec<GitOpsReadGap> {
    let kinds: Vec<&KnownKind> = kinds
        .iter()
        .filter(|kind| {
            served
                .iter()
                .any(|api| api.kind == kind.kind && api.group == kind.group)
        })
        .collect();
    let reviews: Vec<_> = kinds
        .iter()
        .flat_map(|kind| VERBS.map(|verb| review(client, kind, verb)))
        .collect();
    let answers = bounded_join_all(reviews, limit).await;
    kinds
        .iter()
        .zip(answers.chunks(VERBS.len()))
        .flat_map(|(kind, answers)| {
            [GitOpsReadOutcome::Denied, GitOpsReadOutcome::Failed]
                .into_iter()
                .filter_map(move |outcome| {
                    let verbs: Vec<&str> = VERBS
                        .into_iter()
                        .zip(answers)
                        .filter(|(_, answer)| **answer == Some(outcome))
                        .map(|(verb, _)| verb)
                        .collect();
                    (!verbs.is_empty()).then(|| GitOpsReadGap {
                        permission: format!("{} {}.{}", verbs.join(", "), kind.plural, kind.group),
                        namespace: None,
                        outcome,
                    })
                })
        })
        .collect()
}

/// `None` when the read is allowed. A review without a clear answer failed.
async fn review(client: &Client, kind: &KnownKind, verb: &str) -> Option<GitOpsReadOutcome> {
    let review = SelfSubjectAccessReview {
        spec: SelfSubjectAccessReviewSpec {
            resource_attributes: Some(ResourceAttributes {
                group: Some(kind.group.to_owned()),
                resource: Some(kind.plural.to_owned()),
                verb: Some(verb.to_owned()),
                ..Default::default()
            }),
            non_resource_attributes: None,
        },
        ..Default::default()
    };
    let answer = Api::<SelfSubjectAccessReview>::all(client.clone())
        .create(&PostParams::default(), &review)
        .await;
    match answer.ok().and_then(|review| review.status) {
        Some(status) if status.allowed && status.denied != Some(true) => None,
        Some(status)
            if status
                .evaluation_error
                .as_deref()
                .unwrap_or_default()
                .is_empty() =>
        {
            Some(GitOpsReadOutcome::Denied)
        }
        _ => Some(GitOpsReadOutcome::Failed),
    }
}
