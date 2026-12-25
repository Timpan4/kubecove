//! From a workload back to the profiled objects that name it, or that name a Secret it uses.

use super::compatibility::Served;
use super::definition::{KindRef, Link, Profile};
use super::project::{MAX_ITEMS, Named, headline, names};
use super::resolve::{Gap, MAX_LISTED};
use super::{Open, empty, ends_request};
use crate::commands::helpers::list_params;
use crate::models::{
    AppError, AppErrorKind, ProfileLink, ProfileLinkState, ProfileTarget, ResourceProfile,
};
use futures_util::future::try_join_all;
use kube::api::{ApiResource, DynamicObject, ObjectList};
use kubecove_kube::commands::builtin_kinds::{BuiltinKind, builtin_kind};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// One kind of object that may lead to the open workload.
pub(super) struct Backlink {
    profile: &'static Profile,
    link: &'static Link,
    label: &'static str,
    /// The link names a Secret that the workload uses, not the workload itself.
    by_secret: bool,
    workload: ApiResource,
}

/// The backlinks worth reading for an open object, without those of profiles that are off.
pub(super) fn candidates(
    profiles: &'static [Profile],
    group: &str,
    version: &str,
    target: &ProfileTarget,
) -> Vec<Backlink> {
    let kind = target.kind.as_str();
    let enabled = profiles
        .iter()
        .filter(|profile| !target.disabled.contains(&profile.id));
    let links = || {
        enabled.clone().flat_map(|profile| {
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
            let by_secret = link.kinds.iter().any(is_secret);
            (by_secret || link.kinds.iter().any(|own| own.is(group, kind))).then(|| Backlink {
                profile,
                link,
                label,
                by_secret,
                workload: workload.clone(),
            })
        })
        .collect()
}

/// What an object that leads to the open workload names.
enum Lead {
    Workload,
    Secret(String, SecretUse),
}

impl Lead {
    /// The text beside the backlink.
    fn message(self) -> Option<String> {
        match self {
            Self::Workload => None,
            Self::Secret(name, SecretUse::Mounted) => {
                Some(format!("for Secret {name}, mounted here"))
            }
            Self::Secret(name, SecretUse::Environment) => {
                Some(format!("for Secret {name}, in the environment here"))
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SecretUse {
    Mounted,
    Environment,
}

type Secrets = BTreeMap<String, SecretUse>;

fn is_secret(kind: &KindRef) -> bool {
    kind.is("", "Secret")
}

#[derive(Default)]
struct Found {
    links: Vec<ProfileLink>,
    notes: Vec<String>,
    /// The cluster serves no version that the profile covers.
    unserved: Option<&'static Profile>,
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
        let secrets = used_secrets(&workload.kind, &object.data);
        let found = try_join_all(
            candidates
                .iter()
                .filter(|own| !own.by_secret || !secrets.is_empty())
                .map(|own| self.find_backlinks(own, &secrets)),
        )
        .await?;
        let unserved: Vec<_> = found.iter().filter_map(|found| found.unserved).collect();
        for found in found {
            related.links.extend(found.links);
            related.notes.extend(found.notes);
        }
        related
            .notes
            .extend(self.changed_versions(&unserved).await?);
        Ok((!related.links.is_empty() || !related.notes.is_empty()).then_some(related))
    }

    async fn find_backlinks(&self, own: &Backlink, secrets: &Secrets) -> Result<Found, AppError> {
        let title = &own.profile.title;
        let (resource, listed) = match self.list_profiled(own.profile).await? {
            Ok(listed) => listed,
            Err(gap) => return Ok(gap),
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
                condition: headline(own.profile, item),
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

    /// The profiled objects here, at the first covered version that the cluster serves, or why
    /// there are none.
    async fn list_profiled(
        &self,
        profile: &'static Profile,
    ) -> Result<Result<(ApiResource, ObjectList<DynamicObject>), Found>, AppError> {
        let title = &profile.title;
        let plural = &profile.plural;
        let params = list_params().limit(MAX_LISTED);
        for version in &profile.versions {
            let resource = profile.resource(version);
            let error = match self.api(&resource, true).list(&params).await {
                Ok(listed) => return Ok(Ok((resource, listed))),
                Err(error) => error,
            };
            let note = match Gap::of(error, &resource, "")?.state {
                ProfileLinkState::Missing => continue,
                // A missing kind also answers "forbidden" to a user without rights to it.
                ProfileLinkState::Denied if self.is_unserved(&resource).await? => continue,
                ProfileLinkState::Denied => {
                    format!("{title} not checked: you have no permission to list {plural}.")
                }
                _ => format!("{title} not checked: {plural} could not be listed."),
            };
            return Ok(Err(Found {
                notes: vec![note],
                ..Found::default()
            }));
        }
        Ok(Err(Found {
            unserved: Some(profile),
            ..Found::default()
        }))
    }

    /// Says which of these profiles the cluster has only at a version they do not cover. A
    /// cluster without the kind gets no note.
    async fn changed_versions(&self, unserved: &[&Profile]) -> Result<Vec<String>, AppError> {
        if unserved.is_empty() {
            return Ok(Vec::new());
        }
        let groups = match self.client.list_api_groups().await {
            Ok(groups) => groups.groups,
            Err(error) => {
                let error = AppError::from(error);
                return if ends_request(&error) {
                    Err(error)
                } else {
                    Ok(Vec::new())
                };
            }
        };
        let mut notes = Vec::new();
        for profile in unserved {
            let served = Served::of(self.client, &groups, profile).await?;
            if !served.versions.is_empty() {
                notes.push(format!(
                    "{} not checked: {}.",
                    profile.title,
                    served.mismatch(profile)
                ));
            }
        }
        Ok(notes)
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

    /// What `item` names: the open workload or a Secret it uses.
    fn leads_here(&self, own: &Backlink, item: &DynamicObject, secrets: &Secrets) -> Option<Lead> {
        // An object whose fields are not as expected names nothing.
        let names = names(own.link, &item.data).ok()?;
        names.into_iter().flatten().find_map(|named| {
            let Named::Kind { kind, name } = named else {
                return None;
            };
            let resource = &own.link.kinds[kind].resource;
            if own.by_secret {
                let used = *secrets.get(&name)?;
                return Some(Lead::Secret(name, used));
            }
            let is_open = resource.group == own.workload.group
                && resource.kind == own.workload.kind
                && name == self.target.name;
            is_open.then_some(Lead::Workload)
        })
    }
}

/// The Secrets that a container of a Pod, or of a workload's Pod template, mounts or reads into
/// its environment.
fn used_secrets(kind: &str, data: &Value) -> Secrets {
    let pod = if kind == "Pod" {
        &data["spec"]
    } else {
        &data["spec"]["template"]["spec"]
    };
    let containers: Vec<&Value> = ["initContainers", "containers", "ephemeralContainers"]
        .into_iter()
        .filter_map(|field| pod[field].as_array())
        .flatten()
        .collect();
    let entries = |field: &'static str| {
        containers
            .iter()
            .filter_map(move |container| container[field].as_array())
            .flatten()
    };
    let mounted: BTreeSet<&str> = entries("volumeMounts")
        .filter_map(|mount| mount["name"].as_str())
        .collect();
    let mounts = pod["volumes"]
        .as_array()
        .into_iter()
        .flatten()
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
        });
    let environment = entries("env")
        .map(|own| &own["valueFrom"]["secretKeyRef"]["name"])
        .chain(entries("envFrom").map(|own| &own["secretRef"]["name"]));
    // A mount is inserted last, so it wins for a Secret used both ways.
    environment
        .map(|name| (name, SecretUse::Environment))
        .chain(mounts.map(|name| (name, SecretUse::Mounted)))
        .filter_map(|(name, used)| Some((name.as_str()?.to_string(), used)))
        .collect()
}
