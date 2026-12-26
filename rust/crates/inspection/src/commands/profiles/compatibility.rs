//! What a context has of what a profile needs: the versions it serves and the permission for each
//! read. It asks discovery and access reviews, and reads no object.

use super::definition::{KindRef, Profile, bundled};
use super::ends_request;
use crate::commands::helpers::{validate_api_resource, validate_namespace};
use crate::commands::{BackendCancellationRegistry, ClusterAccess, FiniteRead, diagnostic_field};
use crate::models::{
    AppError, AppErrorKind, ProfileCompatibility, ProfileRead, ProfileReadState, ProfileSummary,
    ProfileSupport,
};
use crate::runtime::State;
use chrono::{SecondsFormat, Utc};
use futures_util::{StreamExt, TryStreamExt, stream};
use k8s_openapi::api::authorization::v1::{
    ResourceAttributes, SelfSubjectAccessReview, SelfSubjectAccessReviewSpec,
};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::APIGroup;
use kube::Client;
use kube::api::{Api, ApiResource, PostParams};
use std::collections::{BTreeMap, BTreeSet};

const MAX_PARALLEL_REVIEWS: usize = 8;
/// Namespaces whose permissions are reviewed. Each costs one review for every read.
pub(super) const MAX_NAMESPACES: usize = 10;

/// The bundled profiles, for the Settings switches. It contacts no cluster.
pub fn list_resource_profiles() -> Result<Vec<ProfileSummary>, AppError> {
    Ok(bundled()
        .iter()
        .map(|profile| ProfileSummary {
            id: profile.id.clone(),
            title: profile.title.clone(),
            api_versions: profile.api_versions(),
            kind: profile.kind.clone(),
        })
        .collect())
}

/// Checks a profile against a context, also while the profile is off. No `namespaces` means all.
pub async fn preview_resource_profile(
    cluster_context: String,
    profile_id: String,
    namespaces: Vec<String>,
    kubeconfig_env_var: Option<String>,
    request_id: Option<String>,
    cancel_scope: Option<String>,
    cancellations: State<'_, BackendCancellationRegistry>,
) -> Result<ProfileCompatibility, AppError> {
    let profile = bundled()
        .iter()
        .find(|profile| profile.id == profile_id)
        .ok_or_else(|| AppError::new("unknown resource profile", AppErrorKind::Validation))?;
    for namespace in &namespaces {
        validate_namespace(Some(namespace))?;
    }
    FiniteRead::new("preview_resource_profile")
        .label("context", &cluster_context)
        .label("profile", &profile.id)
        .cancellable(&cancellations, cancel_scope, request_id)
        .run(
            async {
                let client = ClusterAccess::resolve(kubeconfig_env_var.as_deref())?
                    .read_client(&cluster_context)
                    .await?;
                check(&client, &cluster_context, profile, &namespaces).await
            },
            |checked| vec![diagnostic_field("reads", checked.reads.len())],
        )
        .await
}

/// The versions of a profile's group at which the cluster has its kind.
#[derive(Default)]
pub(super) struct Served {
    pub(super) versions: Vec<String>,
    /// Versions that the cluster lists but whose kinds could not be read.
    unread: Vec<String>,
}

impl Served {
    pub(super) async fn of(
        client: &Client,
        groups: &[APIGroup],
        profile: &Profile,
    ) -> Result<Self, AppError> {
        let mut served = Self::default();
        let versions = groups
            .iter()
            .filter(|group| group.name == profile.group)
            .flat_map(|group| &group.versions);
        for version in versions {
            let api_version = format!("{}/{}", profile.group, version.version);
            match plurals(client, &api_version).await? {
                Some(plurals) if plurals.contains(&profile.plural) => {
                    served.versions.push(api_version);
                }
                Some(_) => {}
                None => served.unread.push(api_version),
            }
        }
        Ok(served)
    }

    fn covers(&self, profile: &Profile) -> bool {
        profile
            .api_versions()
            .iter()
            .any(|version| self.versions.contains(version))
    }

    pub(super) fn mismatch(&self, profile: &Profile) -> String {
        format!(
            "this profile covers {}, and the cluster serves {}",
            profile.api_versions().join(" and "),
            self.versions.join(" and ")
        )
    }
}

/// The resources of one group version, or `None` when they could not be read. A version that the
/// cluster does not serve has none.
async fn plurals(client: &Client, api_version: &str) -> Result<Option<BTreeSet<String>>, AppError> {
    match client.list_api_group_resources(api_version).await {
        Ok(served) => Ok(Some(
            served.resources.into_iter().map(|own| own.name).collect(),
        )),
        Err(error) => {
            let error = checked_error(error)?;
            Ok((error.kind == AppErrorKind::NotFound).then(BTreeSet::new))
        }
    }
}

/// Passes on an error that ends the whole check, and returns any other.
fn checked_error(error: kube::Error) -> Result<AppError, AppError> {
    let signed_out = matches!(&error, kube::Error::Api(status) if status.code == 401);
    let error = AppError::from(error);
    if signed_out || ends_request(&error) {
        Err(error)
    } else {
        Ok(error)
    }
}

pub(super) async fn check(
    client: &Client,
    cluster: &str,
    profile: &Profile,
    namespaces: &[String],
) -> Result<ProfileCompatibility, AppError> {
    let answer = |support, summary: String, served_versions| ProfileCompatibility {
        id: profile.id.clone(),
        cluster: cluster.to_string(),
        checked_at: Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
        support,
        summary,
        served_versions,
        reads: Vec::new(),
        notes: Vec::new(),
    };
    let kind = &profile.kind;
    let groups = match client.list_api_groups().await {
        Ok(groups) => groups.groups,
        Err(error) => {
            checked_error(error)?;
            let summary = "The API versions of this cluster could not be read.".to_string();
            return Ok(answer(ProfileSupport::Unknown, summary, Vec::new()));
        }
    };
    let served = Served::of(client, &groups, profile).await?;
    if !served.covers(profile) {
        return Ok(if !served.unread.is_empty() {
            let summary = format!("{} could not be read.", served.unread.join(" and "));
            answer(ProfileSupport::Unknown, summary, served.versions)
        } else if served.versions.is_empty() {
            let summary = format!(
                "This cluster has no {} {kind} CRD, so there is nothing to show.",
                profile.group
            );
            answer(ProfileSupport::NotServed, summary, Vec::new())
        } else {
            let reason = served.mismatch(profile);
            let summary = format!("Shows the generic view: {reason}.");
            answer(ProfileSupport::VersionMismatch, summary, served.versions)
        });
    }

    let needs = needs(profile, &served);
    let reads = review_needs(client, &needs, namespaces).await?;
    let own_get = reads.first().map(|read| read.state);
    let complete = reads.iter().all(|read| {
        matches!(
            read.state,
            ProfileReadState::Allowed | ProfileReadState::NotServed
        )
    });
    let (support, summary) = if own_get == Some(ProfileReadState::Denied) {
        (
            ProfileSupport::Partial,
            format!("Shows the generic view where you cannot read {kind} objects."),
        )
    } else if complete {
        (
            ProfileSupport::Ready,
            "This context has everything the profile reads.".to_string(),
        )
    } else {
        (
            ProfileSupport::Partial,
            "Works, but the parts below that you cannot read show as gaps.".to_string(),
        )
    };
    let notes = (namespaces.len() > MAX_NAMESPACES)
        .then(|| {
            format!(
                "Only the first {MAX_NAMESPACES} of {} namespaces are checked.",
                namespaces.len()
            )
        })
        .into_iter()
        .collect();
    Ok(ProfileCompatibility {
        reads,
        notes,
        ..answer(support, summary, served.versions)
    })
}

/// One read that the profile does.
struct Need {
    label: String,
    verb: &'static str,
    resource: ApiResource,
    namespaced: bool,
}

impl Need {
    fn permission(&self) -> String {
        let ApiResource { group, plural, .. } = &self.resource;
        if group.is_empty() {
            format!("{} {plural}", self.verb)
        } else {
            format!("{} {plural}.{group}", self.verb)
        }
    }
}

/// Every read of the profile, the one of its own object first.
fn needs(profile: &Profile, served: &Served) -> Vec<Need> {
    let version = profile
        .versions
        .iter()
        .find(|version| {
            served
                .versions
                .contains(&format!("{}/{version}", profile.group))
        })
        .unwrap_or(&profile.versions[0]);
    let own = |label: &str, verb| Need {
        label: label.to_string(),
        verb,
        resource: profile.resource(version),
        namespaced: true,
    };
    let of = |label: &str, verb, kind: &KindRef| Need {
        label: label.to_string(),
        verb,
        resource: kind.resource.clone(),
        namespaced: kind.namespaced,
    };
    let mut needs = vec![own(&profile.kind, "get")];
    if profile.links.iter().any(|link| link.backlink.is_some()) {
        needs.push(own("Links from workloads", "list"));
    }
    for link in &profile.links {
        needs.extend(link.kinds.iter().map(|kind| of(&link.label, "get", kind)));
    }
    needs.extend(
        profile
            .latest_owned
            .iter()
            .map(|(label, kind)| of(label, "list", kind)),
    );
    let mut seen = BTreeSet::new();
    needs.retain(|need| seen.insert(need.permission()));
    needs
}

async fn review_needs(
    client: &Client,
    needs: &[Need],
    namespaces: &[String],
) -> Result<Vec<ProfileRead>, AppError> {
    // The core group is always served.
    let versions: BTreeSet<String> = needs
        .iter()
        .filter(|need| !need.resource.group.is_empty())
        .map(|need| need.resource.api_version.clone())
        .collect();
    let served: BTreeMap<String, Option<BTreeSet<String>>> = stream::iter(versions)
        .map(|version| async move {
            let plurals = plurals(client, &version).await?;
            Ok::<_, AppError>((version, plurals))
        })
        .buffer_unordered(MAX_PARALLEL_REVIEWS)
        .try_collect()
        .await?;

    let mut reviews = Vec::new();
    for (index, need) in needs.iter().enumerate() {
        let known = served
            .get(&need.resource.api_version)
            .and_then(Option::as_ref);
        if known.is_some_and(|plurals| !plurals.contains(&need.resource.plural)) {
            continue;
        }
        if need.namespaced && !namespaces.is_empty() {
            let checked = namespaces.iter().take(MAX_NAMESPACES);
            reviews.extend(checked.map(|namespace| (index, Some(namespace.clone()))));
        } else {
            reviews.push((index, None));
        }
    }
    let answers: Vec<_> = stream::iter(reviews)
        .map(|(index, namespace)| async move {
            let allowed = review(client, &needs[index], namespace.as_deref()).await?;
            Ok::<_, AppError>((index, namespace, allowed))
        })
        .buffered(MAX_PARALLEL_REVIEWS)
        .try_collect()
        .await?;

    Ok(needs
        .iter()
        .enumerate()
        .map(|(index, need)| {
            let own = answers.iter().filter(|(own, ..)| *own == index);
            let (state, message) = outcome(
                need,
                own.map(|(_, namespace, own)| (namespace.as_deref(), *own)),
            );
            ProfileRead {
                label: need.label.clone(),
                permission: need.permission(),
                state,
                message,
            }
        })
        .collect())
}

/// One state for a read over every namespace it was reviewed in. No review means that the
/// cluster does not serve the kind.
fn outcome<'a>(
    need: &Need,
    answers: impl Iterator<Item = (Option<&'a str>, Option<bool>)>,
) -> (ProfileReadState, Option<String>) {
    let answers: Vec<_> = answers.collect();
    if answers.is_empty() {
        let ApiResource {
            api_version, kind, ..
        } = &need.resource;
        let message = format!("this cluster does not serve {api_version} {kind}");
        return (ProfileReadState::NotServed, Some(message));
    }
    let places = |wanted: Option<bool>| {
        let names: Vec<_> = answers
            .iter()
            .filter(|(_, answer)| *answer == wanted)
            .map(|(namespace, _)| match namespace {
                Some(namespace) => *namespace,
                None if need.namespaced => "all namespaces",
                None => "this cluster",
            })
            .collect();
        (!names.is_empty()).then(|| names.join(", "))
    };
    if let Some(places) = places(Some(false)) {
        // A user can still have the permission in single namespaces.
        let cluster_wide = answers.iter().any(|(namespace, _)| namespace.is_none());
        let message = if cluster_wide {
            "no cluster-wide permission".to_string()
        } else {
            format!("no permission in {places}")
        };
        return (ProfileReadState::Denied, Some(message));
    }
    if let Some(places) = places(None) {
        return (
            ProfileReadState::Unknown,
            Some(format!("the permission could not be checked in {places}")),
        );
    }
    (ProfileReadState::Allowed, None)
}

/// Whether the user may do the read, or `None` when the review gives no clear answer.
async fn review(
    client: &Client,
    need: &Need,
    namespace: Option<&str>,
) -> Result<Option<bool>, AppError> {
    validate_api_resource(&need.resource)?;
    let review = SelfSubjectAccessReview {
        spec: SelfSubjectAccessReviewSpec {
            resource_attributes: Some(ResourceAttributes {
                group: Some(need.resource.group.clone()),
                version: Some(need.resource.version.clone()),
                resource: Some(need.resource.plural.clone()),
                verb: Some(need.verb.to_string()),
                namespace: namespace.map(str::to_string),
                ..Default::default()
            }),
            non_resource_attributes: None,
        },
        ..Default::default()
    };
    let answer = Api::<SelfSubjectAccessReview>::all(client.clone())
        .create(&PostParams::default(), &review)
        .await;
    let status = match answer {
        Ok(review) => review.status,
        Err(error) => {
            checked_error(error)?;
            return Ok(None);
        }
    };
    Ok(status.and_then(|status| {
        if status.allowed && status.denied != Some(true) {
            return Some(true);
        }
        let failed = status
            .evaluation_error
            .is_some_and(|error| !error.is_empty());
        (!failed).then_some(false)
    }))
}
