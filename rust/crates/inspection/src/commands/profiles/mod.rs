//! Bundled resource profiles: what to show for a custom kind, as data, and one reader for all of
//! them. A profile adds conditions, scalar fields and links on top of the generic view.
//!
//! `definition` holds and checks the data, `project` reads one object, `resolve` looks up what
//! it names, `backlinks` starts from a workload instead and `compatibility` says what a context
//! lacks. Nothing here knows a specific kind.

mod backlinks;
mod compatibility;
mod definition;
mod project;
mod resolve;

#[cfg(test)]
mod compatibility_tests;
#[cfg(test)]
mod tests;

use crate::commands::helpers::{validate_namespace, validate_path_segment};
use crate::commands::{BackendCancellationRegistry, ClusterAccess, FiniteRead, diagnostic_field};
use crate::models::{AppError, AppErrorKind, ProfileTarget, ResourceProfile};
use crate::runtime::State;
use backlinks::Backlink;
use chrono::{SecondsFormat, Utc};
pub use compatibility::{list_resource_profiles, preview_resource_profile};
use definition::{Profile, bundled};
use kube::Client;
use kube::api::{Api, DynamicObject};

/// Reads the profile of one object, or the profiled objects that a workload is used by. Answers
/// `None` without reading the cluster for a kind that no profile covers or names, and for a
/// profile the user turned off.
pub async fn get_resource_profile(
    cluster_context: String,
    target: ProfileTarget,
    kubeconfig_env_var: Option<String>,
    request_id: Option<String>,
    cancel_scope: Option<String>,
    cancellations: State<'_, BackendCancellationRegistry>,
) -> Result<Option<ResourceProfile>, AppError> {
    let Some(plan) = Plan::of(bundled(), &target) else {
        return Ok(None);
    };
    let Some(namespace) = target.namespace.clone() else {
        return Ok(None);
    };
    validate_path_segment(&target.name, "resource name")?;
    validate_namespace(Some(&namespace))?;
    FiniteRead::new("get_resource_profile")
        .label("context", &cluster_context)
        .label("kind", &target.kind)
        .label("namespace", &namespace)
        .label("name", &target.name)
        .cancellable(&cancellations, cancel_scope, request_id)
        .run(
            async {
                if let Plan::UnknownVersion(profile) = plan {
                    return Ok(Some(unknown_version(profile, &target)));
                }
                let client = ClusterAccess::resolve(kubeconfig_env_var.as_deref())?
                    .read_client(&cluster_context)
                    .await?;
                let open = Open {
                    client: &client,
                    cluster: &cluster_context,
                    namespace: &namespace,
                    target: &target,
                };
                open.read(plan).await
            },
            |profile| {
                let links = profile.as_ref().map_or(0, |profile| profile.links.len());
                vec![diagnostic_field("links", links)]
            },
        )
        .await
}

/// What a target asks for.
enum Plan {
    Profile {
        profile: &'static Profile,
        version: String,
    },
    UnknownVersion(&'static Profile),
    Backlinks(Vec<Backlink>),
}

impl Plan {
    fn of(profiles: &'static [Profile], target: &ProfileTarget) -> Option<Self> {
        let (group, version) = target
            .api_version
            .split_once('/')
            .unwrap_or(("", &target.api_version));
        if let Some(profile) = profiles
            .iter()
            .find(|profile| profile.covers(group, &target.kind))
        {
            if target.disabled.contains(&profile.id) {
                return None;
            }
            return Some(if profile.versions.iter().any(|own| own == version) {
                Self::Profile {
                    profile,
                    version: version.to_string(),
                }
            } else {
                Self::UnknownVersion(profile)
            });
        }
        let backlinks = backlinks::candidates(profiles, group, version, target);
        (!backlinks.is_empty()).then_some(Self::Backlinks(backlinks))
    }
}

/// The object the user has open, and the client to read around it.
struct Open<'a> {
    client: &'a Client,
    cluster: &'a str,
    namespace: &'a str,
    target: &'a ProfileTarget,
}

impl Open<'_> {
    async fn read(&self, plan: Plan) -> Result<Option<ResourceProfile>, AppError> {
        match plan {
            Plan::UnknownVersion(profile) => Ok(Some(unknown_version(profile, self.target))),
            Plan::Backlinks(candidates) => self.read_backlinks(candidates).await,
            Plan::Profile { profile, version } => {
                let resource = profile.resource(&version);
                let api = Api::<DynamicObject>::namespaced_with(
                    self.client.clone(),
                    self.namespace,
                    &resource,
                );
                let object = match api.get(&self.target.name).await {
                    Ok(object) => object,
                    Err(error) => {
                        let gap = resolve::Gap::of(error, &resource, &self.target.name)?;
                        return Ok(Some(generic(profile, &gap.message)));
                    }
                };
                if self.is_replaced(object.metadata.uid.as_deref()) {
                    let reason =
                        "the object you opened was replaced. Reopen it to read the new one";
                    return Ok(Some(generic(profile, reason)));
                }
                let shown = match project::project(profile, &object, Utc::now()) {
                    Ok(shown) => shown,
                    Err(reason) => return Ok(Some(generic(profile, &reason))),
                };
                let links = self
                    .resolve_links(profile, &object, shown.references)
                    .await?;
                Ok(Some(ResourceProfile {
                    conditions: shown.conditions,
                    facts: shown.facts,
                    links,
                    ..empty(&profile.title)
                }))
            }
        }
    }

    fn is_replaced(&self, live: Option<&str>) -> bool {
        self.target
            .uid
            .as_deref()
            .zip(live)
            .is_some_and(|(opened, live)| opened != live)
    }
}

fn empty(title: &str) -> ResourceProfile {
    ResourceProfile {
        title: title.to_string(),
        read_at: Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
        ..ResourceProfile::default()
    }
}

/// The generic view, with the one line that says why.
fn generic(profile: &Profile, reason: &str) -> ResourceProfile {
    ResourceProfile {
        fallback: Some(format!(
            "Showing the generic view: {}.",
            reason.trim_end_matches('.')
        )),
        ..empty(&profile.title)
    }
}

fn unknown_version(profile: &Profile, target: &ProfileTarget) -> ResourceProfile {
    let reason = format!(
        "this profile covers {}, not {}",
        profile.api_versions().join(" and "),
        target.api_version
    );
    generic(profile, &reason)
}

/// Whether a failed read ends the whole request. Cancellation and an expired sign-in say nothing
/// about one object.
fn ends_request(error: &AppError) -> bool {
    matches!(
        error.kind,
        AppErrorKind::Cancelled | AppErrorKind::CredentialUnavailable
    )
}
