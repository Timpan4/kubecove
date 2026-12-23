//! Live reads of the objects a Gateway or route names.

use super::GATEWAY_GROUP;
use super::spec::ObjectKey;
use crate::commands::builtin_kinds::builtin_kind;
use crate::commands::helpers::{list_params, validate_namespace, validate_path_segment};
use crate::commands::resources::api_resource_from_discovered;
use crate::models::{
    AppError, AppErrorKind, DiscoveredResourceKind, GatewayObject, GatewayObjectState,
    GatewayTarget, redact_sensitive_detail,
};
use kube::Client;
use kube::api::{Api, DynamicObject, ObjectList, PartialObjectMeta};
use kube::discovery::{ApiCapabilities, ApiResource, Scope};

/// One page is enough: a reader who needs more is told the list is partial.
pub(super) const PAGE_LIMIT: u32 = 500;
const CANDIDATE_LIMIT: usize = 3;

pub(super) fn resource_kinds(
    resources: &[(ApiResource, ApiCapabilities)],
) -> Vec<DiscoveredResourceKind> {
    resources
        .iter()
        .map(|(resource, capabilities)| DiscoveredResourceKind {
            group: resource.group.clone(),
            version: resource.version.clone(),
            api_version: resource.api_version.clone(),
            kind: resource.kind.clone(),
            plural: resource.plural.clone(),
            short_names: Vec::new(),
            namespaced: capabilities.scope == Scope::Namespaced,
        })
        .collect()
}

pub(super) fn builtin(kind: &str) -> Option<DiscoveredResourceKind> {
    let entry = builtin_kind(kind)?;
    Some(DiscoveredResourceKind {
        group: entry.group.into(),
        version: entry.version.into(),
        api_version: entry.api_version(),
        kind: entry.kind.into(),
        plural: entry.plural.into(),
        short_names: Vec::new(),
        namespaced: entry.namespaced,
    })
}

pub(super) fn failure_state(error: &AppError) -> GatewayObjectState {
    match error.kind {
        AppErrorKind::Forbidden => GatewayObjectState::Denied,
        AppErrorKind::NotFound => GatewayObjectState::Missing,
        _ => GatewayObjectState::Failed,
    }
}

pub(super) fn kube_failure_text(message: Option<&str>) -> String {
    match message {
        Some(message) => format!("Read failed: {}", redact_sensitive_detail(message)),
        None => "Read failed".into(),
    }
}

/// The outcome of one GET.
#[derive(Debug, Clone)]
pub(super) struct ObjectRead {
    pub state: GatewayObjectState,
    pub message: Option<String>,
    pub object: Option<DynamicObject>,
    /// The scope of the kind. An unknown kind counts as namespaced.
    pub namespaced: bool,
    /// The object itself when found, or similar objects when it is missing.
    pub next: Vec<GatewayTarget>,
}

impl ObjectRead {
    pub fn unread(state: GatewayObjectState) -> Self {
        Self {
            state,
            message: None,
            object: None,
            namespaced: true,
            next: Vec::new(),
        }
    }

    pub fn describe(&self, key: &ObjectKey) -> GatewayObject {
        GatewayObject {
            group: key.group.clone(),
            kind: key.kind.clone(),
            namespace: self.namespaced.then(|| key.namespace.clone()),
            name: key.name.clone(),
            state: self.state,
        }
    }
}

pub(super) struct Lookup {
    pub client: Client,
    kinds: Vec<DiscoveredResourceKind>,
    /// The API versions whose discovery failed. A kind missing from `kinds` may be in one.
    pub undiscovered: Option<String>,
}

impl Lookup {
    pub fn new(
        client: Client,
        kinds: Vec<DiscoveredResourceKind>,
        undiscovered: Option<String>,
    ) -> Self {
        Self {
            client,
            kinds,
            undiscovered,
        }
    }

    pub fn gateway_kind(&self, kind: &str) -> Option<&DiscoveredResourceKind> {
        self.kinds.iter().find(|served| served.kind == kind)
    }

    pub fn route_kinds(&self) -> impl Iterator<Item = &DiscoveredResourceKind> {
        self.kinds
            .iter()
            .filter(|served| served.namespaced && served.kind.ends_with("Route"))
    }

    /// Core Services and the group's own kinds are the references looked up here.
    fn kind_of(&self, key: &ObjectKey) -> Option<DiscoveredResourceKind> {
        if key.group == GATEWAY_GROUP {
            self.gateway_kind(&key.kind).cloned()
        } else if key.group.is_empty() && key.kind == "Service" {
            builtin("Service")
        } else {
            None
        }
    }

    /// An object that is not read, with the scope that discovery reports.
    pub fn unread(&self, key: &ObjectKey) -> ObjectRead {
        ObjectRead {
            namespaced: self.kind_of(key).is_none_or(|kind| kind.namespaced),
            ..ObjectRead::unread(GatewayObjectState::NotRead)
        }
    }

    pub fn api(
        &self,
        kind: &DiscoveredResourceKind,
        namespace: Option<&str>,
    ) -> Result<Api<DynamicObject>, AppError> {
        let resource = api_resource_from_discovered(kind)?;
        Ok(match namespace {
            Some(namespace) if kind.namespaced => {
                Api::namespaced_with(self.client.clone(), namespace, &resource)
            }
            _ => Api::all_with(self.client.clone(), &resource),
        })
    }

    /// One page of `kind`, and whether the cluster holds more.
    pub async fn page(
        &self,
        kind: &DiscoveredResourceKind,
        namespace: Option<&str>,
    ) -> Result<(Vec<DynamicObject>, bool), AppError> {
        let list: ObjectList<DynamicObject> = self
            .api(kind, namespace)?
            .list(&list_params().limit(PAGE_LIMIT))
            .await?;
        let partial = has_more(list.metadata.continue_.as_deref());
        Ok((list.items, partial))
    }

    pub async fn object(&self, key: &ObjectKey) -> ObjectRead {
        let Some(kind) = self.kind_of(key) else {
            let undiscovered = self.undiscovered.clone();
            return match undiscovered.filter(|_| key.group == GATEWAY_GROUP) {
                Some(message) => ObjectRead {
                    message: Some(message),
                    ..ObjectRead::unread(GatewayObjectState::Failed)
                },
                None => ObjectRead::unread(GatewayObjectState::Unsupported),
            };
        };
        match self.get(&kind, key).await {
            Ok(object) => ObjectRead {
                state: GatewayObjectState::Found,
                message: None,
                namespaced: kind.namespaced,
                next: vec![target(
                    &kind,
                    Some(&key.namespace),
                    &key.name,
                    object.metadata.uid.clone(),
                )],
                object: Some(object),
            },
            Err(error) => {
                let state = failure_state(&error);
                ObjectRead {
                    next: if state == GatewayObjectState::Missing {
                        self.candidates(&kind, key).await
                    } else {
                        Vec::new()
                    },
                    state,
                    message: Some(error.message),
                    object: None,
                    namespaced: kind.namespaced,
                }
            }
        }
    }

    async fn get(
        &self,
        kind: &DiscoveredResourceKind,
        key: &ObjectKey,
    ) -> Result<DynamicObject, AppError> {
        validate_path_segment(&key.name, "resource name")?;
        validate_namespace(Some(&key.namespace))?;
        let api = self.api(kind, Some(&key.namespace))?;
        api.get(&key.name).await.map_err(AppError::from)
    }

    /// Objects of the missing object's kind and namespace, closest name first.
    /// They are suggestions, so a failed list only leaves them out.
    async fn candidates(
        &self,
        kind: &DiscoveredResourceKind,
        key: &ObjectKey,
    ) -> Vec<GatewayTarget> {
        let Ok(api) = self.api(kind, Some(&key.namespace)) else {
            return Vec::new();
        };
        let Ok(list) = api.list_metadata(&list_params().limit(PAGE_LIMIT)).await else {
            return Vec::new();
        };
        closest(list.items, &key.name)
            .into_iter()
            .map(|object| {
                target(
                    kind,
                    Some(&key.namespace),
                    object.metadata.name.as_deref().unwrap_or_default(),
                    object.metadata.uid.clone(),
                )
            })
            .collect()
    }
}

fn closest(
    mut objects: Vec<PartialObjectMeta<DynamicObject>>,
    name: &str,
) -> Vec<PartialObjectMeta<DynamicObject>> {
    objects.retain(|object| object.metadata.name.is_some());
    objects.sort_by_cached_key(|object| {
        let candidate = object.metadata.name.clone().unwrap_or_default();
        let shared = candidate
            .bytes()
            .zip(name.bytes())
            .take_while(|(left, right)| left == right)
            .count();
        (std::cmp::Reverse(shared), candidate)
    });
    objects.truncate(CANDIDATE_LIMIT);
    objects
}

pub(super) fn has_more(token: Option<&str>) -> bool {
    token.is_some_and(|token| !token.is_empty())
}

pub(super) fn target(
    kind: &DiscoveredResourceKind,
    namespace: Option<&str>,
    name: &str,
    uid: Option<String>,
) -> GatewayTarget {
    GatewayTarget {
        resource_kind: kind.clone(),
        dynamic: kind.group == GATEWAY_GROUP,
        namespace: namespace.filter(|_| kind.namespaced).map(str::to_owned),
        name: name.to_owned(),
        uid,
    }
}
