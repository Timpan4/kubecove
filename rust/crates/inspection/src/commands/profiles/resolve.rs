//! Looks up the objects a profile names. Every lookup asks for metadata only, so a Secret's data
//! never leaves the API server, and nothing but the identity it was found by is passed on.

use super::definition::{KindRef, Profile};
use super::project::{MAX_ITEMS, Named, Reference};
use super::{Open, ends_request};
use crate::commands::helpers::list_params;
use crate::models::{AppError, AppErrorKind, ProfileLink, ProfileLinkState, ProfileObject};
use futures_util::{StreamExt, TryStreamExt, future::try_join_all, stream};
use k8s_openapi::jiff::Timestamp;
use kube::api::{Api, ApiResource, DynamicObject, ObjectMeta};
use std::collections::BTreeMap;

const MAX_PARALLEL_READS: usize = 8;
/// Objects of one kind searched in one namespace.
pub(super) const MAX_LISTED: u32 = 500;

/// Why a read has no answer.
#[derive(Clone)]
pub(super) struct Gap {
    pub(super) state: ProfileLinkState,
    pub(super) message: String,
}

impl Gap {
    /// The gap a failed read of `name` leaves, or of the whole kind when `name` is empty.
    pub(super) fn of(
        error: kube::Error,
        resource: &ApiResource,
        name: &str,
    ) -> Result<Self, AppError> {
        // A served kind's 404 names the object it did not find.
        let names_object = matches!(
            &error,
            kube::Error::Api(status)
                if status.details.as_ref().is_some_and(|details| !name.is_empty() && details.name == name)
        );
        // An expired token says nothing about the object either.
        let signed_out = matches!(&error, kube::Error::Api(status) if status.code == 401);
        let error = AppError::from(error);
        if signed_out || ends_request(&error) {
            return Err(error);
        }
        let ApiResource {
            api_version, kind, ..
        } = resource;
        let (state, message) = match error.kind {
            AppErrorKind::Forbidden => (
                ProfileLinkState::Denied,
                format!("you have no permission to read this {kind}"),
            ),
            AppErrorKind::NotFound if names_object => (
                ProfileLinkState::Missing,
                format!("this {kind} does not exist"),
            ),
            AppErrorKind::NotFound => (
                ProfileLinkState::Missing,
                format!("this cluster does not serve {api_version} {kind}"),
            ),
            _ => (
                ProfileLinkState::Unavailable,
                format!("this {kind} could not be read"),
            ),
        };
        Ok(Self { state, message })
    }
}

/// What a lookup keeps of an object.
#[derive(Clone)]
struct Seen {
    name: String,
    uid: Option<String>,
    created: Option<Timestamp>,
    deleting: bool,
    owners: Vec<String>,
}

impl From<ObjectMeta> for Seen {
    fn from(metadata: ObjectMeta) -> Self {
        Self {
            name: metadata.name.unwrap_or_default(),
            uid: metadata.uid,
            created: metadata.creation_timestamp.map(|time| time.0),
            deleting: metadata.deletion_timestamp.is_some(),
            owners: metadata
                .owner_references
                .unwrap_or_default()
                .into_iter()
                .map(|owner| owner.uid)
                .collect(),
        }
    }
}

impl Seen {
    fn is_owned_by(&self, uid: Option<&str>) -> bool {
        uid.is_some_and(|uid| self.owners.iter().any(|owner| owner == uid))
    }
}

type Lookup = Result<Seen, Gap>;
/// Link index and kind index, with the name.
type Key = (usize, usize, String);

impl Open<'_> {
    pub(super) fn api(&self, resource: &ApiResource, namespaced: bool) -> Api<DynamicObject> {
        let client = self.client.clone();
        if namespaced {
            Api::namespaced_with(client, self.namespace, resource)
        } else {
            Api::all_with(client, resource)
        }
    }

    pub(super) fn object(&self, kind: &KindRef, name: &str, uid: Option<String>) -> ProfileObject {
        ProfileObject {
            cluster: self.cluster.to_string(),
            api_version: kind.resource.api_version.clone(),
            kind: kind.resource.kind.clone(),
            plural: kind.custom.then(|| kind.resource.plural.clone()),
            namespace: kind.namespaced.then(|| self.namespace.to_string()),
            name: name.to_string(),
            uid,
        }
    }

    pub(super) async fn resolve_links(
        &self,
        profile: &Profile,
        object: &DynamicObject,
        references: Vec<Reference>,
    ) -> Result<Vec<ProfileLink>, AppError> {
        let uid = object.metadata.uid.as_deref();
        let mut used = vec![0; profile.links.len()];
        let mut keys: Vec<Key> = Vec::new();
        for reference in &references {
            if let Some(Named::Kind { kind, name }) = &reference.name {
                used[reference.link] += 1;
                if used[reference.link] <= MAX_ITEMS {
                    keys.push((reference.link, *kind, name.clone()));
                }
            }
        }
        let lookups = stream::iter(keys)
            .map(|key| async move {
                let kind = &profile.links[key.0].kinds[key.1];
                let api = self.api(&kind.resource, kind.namespaced);
                let found = match api.get_metadata(&key.2).await {
                    Ok(found) => Ok(Seen::from(found.metadata)),
                    Err(error) => Err(Gap::of(error, &kind.resource, &key.2)?),
                };
                Ok::<_, AppError>((key, found))
            })
            .buffer_unordered(MAX_PARALLEL_READS)
            .try_collect::<BTreeMap<Key, Lookup>>();
        let owned = try_join_all(
            profile
                .latest_owned
                .iter()
                .map(|(label, kind)| self.latest_owned(label, kind, uid)),
        );
        let (lookups, owned) = futures_util::try_join!(lookups, owned)?;

        let mut links: Vec<_> = references
            .iter()
            .map(|reference| self.link(profile, reference, &lookups, uid))
            .collect();
        links.extend(owned);
        Ok(links)
    }

    fn link(
        &self,
        profile: &Profile,
        reference: &Reference,
        lookups: &BTreeMap<Key, Lookup>,
        uid: Option<&str>,
    ) -> ProfileLink {
        let link = &profile.links[reference.link];
        let settled = |object, state, message| ProfileLink {
            label: link.label.clone(),
            object,
            state,
            message,
            condition: None,
        };
        let (kind, name) = match &reference.name {
            None => return settled(None, ProfileLinkState::NotSet, None),
            Some(Named::Unsupported(shown)) => {
                let message = format!("{shown} is not a kind this profile checks");
                return settled(None, ProfileLinkState::Unsupported, Some(message));
            }
            Some(Named::Kind { kind, name }) => (*kind, name),
        };
        let kind_ref = &link.kinds[kind];
        let Some(lookup) = lookups.get(&(reference.link, kind, name.clone())) else {
            let message = format!("only the first {MAX_ITEMS} are checked");
            let object = self.object(kind_ref, name, None);
            return settled(Some(object), ProfileLinkState::Unavailable, Some(message));
        };
        let seen = match lookup {
            Ok(seen) => seen,
            Err(gap) => {
                let object = self.object(kind_ref, name, None);
                return settled(Some(object), gap.state, Some(gap.message.clone()));
            }
        };
        let object = Some(self.object(kind_ref, name, seen.uid.clone()));
        if link.owned && !seen.is_owned_by(uid) {
            let message = format!("this {} does not own it", profile.kind);
            return settled(object, ProfileLinkState::Unowned, Some(message));
        }
        if let Some(later) = link.created_before {
            match newer_than(profile, later, seen, lookups, uid) {
                Order::Newer(name) => {
                    let message =
                        format!("newer than {name}, which was made for an earlier target");
                    return settled(object, ProfileLinkState::Replaced, Some(message));
                }
                Order::Unknown if !seen.deleting => {
                    let label = &profile.links[later].label;
                    let message = format!("cannot tell if it was replaced without the {label}");
                    return settled(object, ProfileLinkState::Found, Some(message));
                }
                Order::Unknown | Order::Older => {}
            }
        }
        let message = seen.deleting.then(|| "it is being deleted".to_string());
        settled(object, ProfileLinkState::Found, message)
    }

    /// The newest object of `kind` that the open one owns by UID.
    async fn latest_owned(
        &self,
        label: &str,
        kind: &KindRef,
        uid: Option<&str>,
    ) -> Result<ProfileLink, AppError> {
        let settled = |object, state, message| ProfileLink {
            label: label.to_string(),
            object,
            state,
            message,
            condition: None,
        };
        let params = list_params().limit(MAX_LISTED);
        let api = self.api(&kind.resource, kind.namespaced);
        let listed = match api.list_metadata(&params).await {
            Ok(listed) => listed,
            Err(error) => {
                let gap = Gap::of(error, &kind.resource, "")?;
                let message = match gap.state {
                    ProfileLinkState::Missing => gap.message,
                    ProfileLinkState::Denied => {
                        format!("you have no permission to list {}", kind.resource.plural)
                    }
                    _ => format!("{} could not be listed", kind.resource.plural),
                };
                return Ok(settled(None, gap.state, Some(message)));
            }
        };
        let truncated = listed
            .metadata
            .continue_
            .is_some_and(|token| !token.is_empty());
        let latest = listed
            .items
            .into_iter()
            .map(|item| Seen::from(item.metadata))
            .filter(|seen| seen.is_owned_by(uid))
            .max_by(|a, b| (a.created, &a.name).cmp(&(b.created, &b.name)));
        let partial = truncated.then(|| {
            format!(
                "only the first {MAX_LISTED} {} were checked",
                kind.resource.plural
            )
        });
        Ok(match latest {
            Some(seen) => settled(
                Some(self.object(kind, &seen.name, seen.uid.clone())),
                ProfileLinkState::Found,
                partial,
            ),
            None if truncated => settled(None, ProfileLinkState::Unavailable, partial),
            None => settled(
                None,
                ProfileLinkState::Missing,
                Some("no object names this one as its owner".into()),
            ),
        })
    }
}

enum Order {
    Older,
    Newer(String),
    Unknown,
}

/// Whether `seen` is newer than the object of link `later`, which was made for it.
fn newer_than(
    profile: &Profile,
    later: usize,
    seen: &Seen,
    lookups: &BTreeMap<Key, Lookup>,
    uid: Option<&str>,
) -> Order {
    let Some(((_, kind, name), lookup)) = lookups.iter().find(|((link, ..), _)| *link == later)
    else {
        return Order::Older; // Nothing was made for it yet.
    };
    let Ok(made) = lookup else {
        return Order::Unknown;
    };
    match (seen.created, made.created) {
        (Some(seen), Some(created)) if made.is_owned_by(uid) => {
            if seen > created {
                let kind = &profile.links[later].kinds[*kind].resource.kind;
                Order::Newer(format!("{kind} {name}"))
            } else {
                Order::Older
            }
        }
        _ => Order::Unknown,
    }
}
