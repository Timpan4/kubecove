//! From a workload back to the profiled objects that name it, or that name a Secret it mounts.

use super::definition::{KindRef, Link, Profile};
use super::project::{MAX_ITEMS, Named, names};
use super::resolve::{Gap, MAX_LISTED};
use super::{Open, empty, ends_request};
use crate::commands::helpers::list_params;
use crate::models::{AppError, AppErrorKind, ProfileLink, ProfileLinkState, ResourceProfile};
use futures_util::future::try_join_all;
use kube::api::{ApiResource, DynamicObject};
use kubecove_kube::commands::builtin_kinds::{BuiltinKind, builtin_kind};
use serde_json::Value;
use std::collections::BTreeSet;

/// One kind of object that may lead to the open workload.
pub(super) struct Backlink {
    profile: &'static Profile,
    link: &'static Link,
    label: &'static str,
    /// The link names a Secret that the workload mounts, not the workload itself.
    mounted: bool,
    workload: ApiResource,
}

/// The backlinks worth reading for an open object of this kind.
pub(super) fn candidates(
    profiles: &'static [Profile],
    group: &str,
    version: &str,
    kind: &str,
) -> Vec<Backlink> {
    let links = || {
        profiles.iter().flat_map(|profile| {
            profile
                .links
                .iter()
                .filter_map(move |link| Some((profile, link, link.backlink.as_deref()?)))
        })
    };
    let named = links().find_map(|(_, link, _)| {
        let own = link.kinds.iter().find(|own| own.is(group, kind))?;
        (own.resource.version == version && !is_secret(own)).then(|| own.resource.clone())
    });
    let pods = matches!(
        kind,
        "Pod" | "ReplicaSet" | "Deployment" | "StatefulSet" | "DaemonSet"
    )
    .then(|| builtin_kind(kind))
    .flatten()
    .filter(|own| own.group == group && own.version == version)
    .map(BuiltinKind::api_resource);
    let Some(workload) = pods.or(named) else {
        return Vec::new();
    };
    links()
        .filter_map(|(profile, link, label)| {
            let mounted = link.kinds.iter().any(is_secret);
            (mounted || link.kinds.iter().any(|own| own.is(group, kind))).then(|| Backlink {
                profile,
                link,
                label,
                mounted,
                workload: workload.clone(),
            })
        })
        .collect()
}

/// What an object that leads to the open workload names.
enum Lead {
    Workload,
    MountedSecret(String),
}

impl Lead {
    /// The text beside the backlink.
    fn message(self) -> Option<String> {
        match self {
            Self::Workload => None,
            Self::MountedSecret(name) => Some(format!("for Secret {name}, mounted here")),
        }
    }
}

fn is_secret(kind: &KindRef) -> bool {
    kind.is("", "Secret")
}

#[derive(Default)]
struct Found {
    links: Vec<ProfileLink>,
    notes: Vec<String>,
}

impl Open<'_> {
    /// `None` when nothing leads here and nothing was left unread.
    pub(super) async fn read_backlinks(
        &self,
        candidates: Vec<Backlink>,
    ) -> Result<Option<ResourceProfile>, AppError> {
        let Some(workload) = candidates.first().map(|own| own.workload.clone()) else {
            return Ok(None);
        };
        let mut related = empty("Related objects");
        let object = match self.api(&workload, true).get(&self.target.name).await {
            Ok(object) => object,
            Err(error) => {
                let gap = Gap::of(error, &workload, &self.target.name)?;
                related.notes.push(format!("Not checked: {}.", gap.message));
                return Ok(Some(related));
            }
        };
        if self.is_replaced(object.metadata.uid.as_deref()) {
            let note = "Not checked: the object you opened was replaced.";
            related.notes.push(note.into());
            return Ok(Some(related));
        }
        let secrets = mounted_secrets(&workload.kind, &object.data);
        let found = try_join_all(
            candidates
                .iter()
                .filter(|own| !own.mounted || !secrets.is_empty())
                .map(|own| self.find_backlinks(own, &secrets)),
        )
        .await?;
        for found in found {
            related.links.extend(found.links);
            related.notes.extend(found.notes);
        }
        Ok((!related.links.is_empty() || !related.notes.is_empty()).then_some(related))
    }

    async fn find_backlinks(
        &self,
        own: &Backlink,
        secrets: &BTreeSet<String>,
    ) -> Result<Found, AppError> {
        let resource = own.profile.resource(&own.profile.versions[0]);
        let title = &own.profile.title;
        let params = list_params().limit(MAX_LISTED);
        let listed = match self.api(&resource, true).list(&params).await {
            Ok(listed) => listed,
            Err(error) => {
                let note = match Gap::of(error, &resource, "")?.state {
                    // The cluster does not have the kind, so nothing of it can lead here.
                    ProfileLinkState::Missing => None,
                    // A missing kind also answers "forbidden" to a user without rights to it.
                    ProfileLinkState::Denied if self.is_unserved(&resource).await? => None,
                    ProfileLinkState::Denied => Some(format!(
                        "{title} not checked: you have no permission to list {}.",
                        resource.plural
                    )),
                    _ => Some(format!(
                        "{title} not checked: {} could not be listed.",
                        resource.plural
                    )),
                };
                return Ok(Found {
                    links: Vec::new(),
                    notes: note.into_iter().collect(),
                });
            }
        };
        let mut found = Found::default();
        if listed
            .metadata
            .continue_
            .is_some_and(|token| !token.is_empty())
        {
            found.notes.push(format!(
                "{title} partly checked: only the first {MAX_LISTED} {} were read.",
                resource.plural
            ));
        }
        let kind = KindRef {
            resource,
            namespaced: true,
            custom: true,
        };
        let mut matches = 0;
        for item in &listed.items {
            let Some(lead) = self.leads_here(own, item, secrets) else {
                continue;
            };
            matches += 1;
            if matches > MAX_ITEMS {
                continue;
            }
            let name = item.metadata.name.as_deref().unwrap_or_default();
            found.links.push(ProfileLink {
                label: own.label.to_string(),
                object: Some(self.object(&kind, name, item.metadata.uid.clone())),
                state: ProfileLinkState::Found,
                message: lead.message(),
            });
        }
        if matches > MAX_ITEMS {
            found.notes.push(format!(
                "{} more {} lead here.",
                matches - MAX_ITEMS,
                kind.resource.plural
            ));
        }
        Ok(found)
    }

    /// Whether discovery says that the cluster has no such kind. A failed discovery does not.
    async fn is_unserved(&self, resource: &ApiResource) -> Result<bool, AppError> {
        let read = self
            .client
            .list_api_group_resources(&resource.api_version)
            .await;
        match read {
            Ok(served) => Ok(!served
                .resources
                .iter()
                .any(|own| own.name == resource.plural)),
            Err(error) => {
                let error = AppError::from(error);
                if ends_request(&error) {
                    return Err(error);
                }
                Ok(error.kind == AppErrorKind::NotFound)
            }
        }
    }

    /// What `item` names: the open workload or a Secret it mounts.
    fn leads_here(
        &self,
        own: &Backlink,
        item: &DynamicObject,
        secrets: &BTreeSet<String>,
    ) -> Option<Lead> {
        // An object whose fields are not as expected names nothing.
        let names = names(own.link, &item.data).ok()?;
        names.into_iter().flatten().find_map(|named| {
            let Named::Kind { kind, name } = named else {
                return None;
            };
            let resource = &own.link.kinds[kind].resource;
            if own.mounted {
                return secrets.contains(&name).then_some(Lead::MountedSecret(name));
            }
            let is_open = resource.group == own.workload.group
                && resource.kind == own.workload.kind
                && name == self.target.name;
            is_open.then_some(Lead::Workload)
        })
    }
}

/// Names of the Secrets in the volumes that a container of a Pod, or of a workload's Pod
/// template, mounts.
fn mounted_secrets(kind: &str, data: &Value) -> BTreeSet<String> {
    let pod = if kind == "Pod" {
        &data["spec"]
    } else {
        &data["spec"]["template"]["spec"]
    };
    let mounted: BTreeSet<&str> = ["initContainers", "containers", "ephemeralContainers"]
        .into_iter()
        .filter_map(|field| pod[field].as_array())
        .flatten()
        .filter_map(|container| container["volumeMounts"].as_array())
        .flatten()
        .filter_map(|mount| mount["name"].as_str())
        .collect();
    let volumes = pod["volumes"].as_array().into_iter().flatten();
    volumes
        .filter(|volume| {
            volume["name"]
                .as_str()
                .is_some_and(|name| mounted.contains(name))
        })
        .flat_map(|volume| {
            let projected = volume["projected"]["sources"].as_array();
            let projected = projected
                .into_iter()
                .flatten()
                .map(|source| &source["secret"]["name"]);
            std::iter::once(&volume["secret"]["secretName"]).chain(projected)
        })
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect()
}
