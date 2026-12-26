//! Which cluster object a manifest names, and what its metadata says about its owner.
use crate::commands::helpers::{self, YamlBudget, YamlReadError};
use crate::models::{AppError, AppErrorKind, PlanObjectRef};
use futures_util::{StreamExt as _, stream};
use kube::{
    Client,
    api::{Api, ApiResource, DynamicObject},
    core::{GroupVersion, GroupVersionKind},
    discovery::{self, Scope},
};
use kubecove_kube::commands::helpers::{
    validate_path_segment,
    write_outcome::{plain_error, status_code},
};
use serde_json::{Map, Value, json};
use std::collections::{BTreeSet, HashMap};

pub(super) const READ_CONCURRENCY: usize = 8;
pub(super) const CRD: &str = "CustomResourceDefinition";

const MANAGED_BY: &str = "app.kubernetes.io/managed-by";
const INSTANCE: &str = "app.kubernetes.io/instance";
const HOOK: &str = "helm.sh/hook";
const RELEASE_NAME: &str = "meta.helm.sh/release-name";
const RELEASE_NAMESPACE: &str = "meta.helm.sh/release-namespace";
const RESOURCE_POLICY: &str = "helm.sh/resource-policy";

/// Helm's `UninstallOrder`. Other kinds come last, by name.
const UNINSTALL_ORDER: [&str; 38] = [
    "ValidatingWebhookConfiguration",
    "MutatingWebhookConfiguration",
    "APIService",
    "Ingress",
    "IngressClass",
    "Service",
    "CronJob",
    "Job",
    "StatefulSet",
    "HorizontalPodAutoscaler",
    "Deployment",
    "ReplicaSet",
    "ReplicationController",
    "Pod",
    "DaemonSet",
    "RoleBindingList",
    "RoleBinding",
    "RoleList",
    "Role",
    "ClusterRoleBindingList",
    "ClusterRoleBinding",
    "ClusterRoleList",
    "ClusterRole",
    CRD,
    "PersistentVolumeClaim",
    "PersistentVolume",
    "StorageClass",
    "ConfigMap",
    "SecretList",
    "Secret",
    "ServiceAccount",
    "PodDisruptionBudget",
    "PodSecurityPolicy",
    "LimitRange",
    "ResourceQuota",
    "NetworkPolicy",
    "Namespace",
    "PriorityClass",
];

/// The release that an object belongs to.
#[derive(Clone, Copy)]
pub(super) struct Release<'a> {
    pub(super) name: &'a str,
    pub(super) namespace: &'a str,
}

/// Group, kind, namespace and name. The version is left out, because one object is served at many.
pub(super) type Key = (String, String, Option<String>, String);

#[derive(Clone)]
pub(super) struct Target {
    pub(super) resource: ApiResource,
    /// Absent for a cluster-scoped object.
    pub(super) namespace: Option<String>,
    pub(super) name: String,
}

impl Target {
    pub(super) fn api(&self, client: &Client) -> Api<DynamicObject> {
        match &self.namespace {
            Some(namespace) => Api::namespaced_with(client.clone(), namespace, &self.resource),
            None => Api::all_with(client.clone(), &self.resource),
        }
    }

    pub(super) fn reference(&self) -> PlanObjectRef {
        PlanObjectRef {
            api_version: self.resource.api_version.clone(),
            kind: self.resource.kind.clone(),
            namespace: self.namespace.clone(),
            name: self.name.clone(),
        }
    }

    pub(super) fn title(&self) -> String {
        title(&self.reference())
    }

    pub(super) fn key(&self) -> Key {
        (
            self.resource.group.clone(),
            self.resource.kind.clone(),
            self.namespace.clone(),
            self.name.clone(),
        )
    }
}

/// `Kind namespace/name`.
pub(super) fn title(reference: &PlanObjectRef) -> String {
    match &reference.namespace {
        Some(namespace) => format!("{} {namespace}/{}", reference.kind, reference.name),
        None => format!("{} {}", reference.kind, reference.name),
    }
}

pub(super) fn place(namespace: Option<&str>) -> String {
    namespace.map_or_else(
        || "in the cluster".into(),
        |namespace| format!("in {namespace}"),
    )
}

pub(super) fn text<'a>(object: &'a Value, pointer: &str) -> &'a str {
    object
        .pointer(pointer)
        .and_then(Value::as_str)
        .unwrap_or_default()
}

pub(super) fn kind_of(object: &Value) -> &str {
    text(object, "/kind")
}

pub(super) fn annotation<'a>(object: &'a Value, key: &str) -> Option<&'a str> {
    object
        .get("metadata")?
        .get("annotations")?
        .get(key)?
        .as_str()
}

pub(super) fn label<'a>(object: &'a Value, key: &str) -> Option<&'a str> {
    object.get("metadata")?.get("labels")?.get(key)?.as_str()
}

/// Names the object as its manifest does, for one that no API serves.
pub(super) fn named(object: &Value, release_namespace: &str) -> PlanObjectRef {
    let namespace = text(object, "/metadata/namespace");
    PlanObjectRef {
        api_version: text(object, "/apiVersion").into(),
        kind: kind_of(object).into(),
        namespace: Some(if namespace.is_empty() {
            release_namespace.into()
        } else {
            namespace.into()
        }),
        name: text(object, "/metadata/name").into(),
    }
}

/// Helm applies the items of a `List` one by one.
pub(super) fn flatten(objects: impl IntoIterator<Item = Value>) -> Vec<Value> {
    let mut flat = Vec::new();
    for mut object in objects {
        let is_list = kind_of(&object).ends_with("List");
        match object.get_mut("items").map(Value::take) {
            Some(Value::Array(items)) if is_list => flat.extend(flatten(items)),
            Some(items) => {
                object["items"] = items;
                flat.push(object);
            }
            None => flat.push(object),
        }
    }
    flat
}

/// Reads a stored manifest without the engine. Only identity, metadata and Secret text may be taken
/// from it: Helm reads YAML 1.1, so another field can have another value there.
pub(super) fn parse_yaml(manifest: &str) -> Result<Vec<Value>, AppError> {
    // The parser's message can quote the line.
    let documents = helpers::parse_yaml(manifest, &mut YamlBudget::default()).map_err(|error| {
        let message = match error {
            YamlReadError::TooLarge => {
                "The stored manifest of this release expands to more data than KubeCove reads."
            }
            YamlReadError::Invalid(_) => "The stored manifest of this release is not valid YAML.",
        };
        AppError::new(message, AppErrorKind::InvalidResource)
    })?;
    let mut objects = Vec::new();
    for document in documents {
        match json_value(document) {
            Value::Object(object) if !object.is_empty() => objects.push(Value::Object(object)),
            _ => {}
        }
    }
    Ok(flatten(objects))
}

pub(super) fn json_value(value: serde_yaml::Value) -> Value {
    use serde_yaml::Value as Yaml;
    match value {
        Yaml::Null => Value::Null,
        Yaml::Bool(value) => Value::Bool(value),
        Yaml::Number(number) => number
            .as_i64()
            .map(Value::from)
            .or_else(|| number.as_u64().map(Value::from))
            .or_else(|| number.as_f64().map(Value::from))
            .unwrap_or_default(),
        Yaml::String(text) => Value::String(text),
        Yaml::Sequence(items) => Value::Array(items.into_iter().map(json_value).collect()),
        Yaml::Mapping(fields) => Value::Object(
            fields
                .into_iter()
                .map(|(key, value)| {
                    let key = match json_value(key) {
                        Value::String(key) => key,
                        other => other.to_string(),
                    };
                    (key, json_value(value))
                })
                .collect(),
        ),
        Yaml::Tagged(tagged) => json_value(tagged.value),
    }
}

pub(super) enum Kind {
    Served {
        resource: ApiResource,
        namespaced: bool,
    },
    /// A CRD that this operation creates first.
    Planned {
        resource: ApiResource,
        namespaced: bool,
    },
    Missing,
    /// The API did not answer, so nothing about the kind is known.
    Unavailable(String),
}

/// What the cluster serves of the kinds that the manifests name, at exactly their versions.
pub(super) struct Kinds(HashMap<(String, String), Kind>);

impl Kinds {
    /// `crds` are the definitions that this operation creates before the objects need them.
    pub(super) async fn read<'a>(
        client: &Client,
        objects: impl IntoIterator<Item = &'a Value>,
        crds: impl IntoIterator<Item = &'a Value>,
    ) -> Result<Self, AppError> {
        let wanted: BTreeSet<(String, String)> = objects
            .into_iter()
            .map(|object| (text(object, "/apiVersion").into(), kind_of(object).into()))
            .collect();
        let versions: BTreeSet<String> =
            wanted.iter().map(|(version, _)| version.clone()).collect();
        let answers: Vec<_> = stream::iter(versions)
            .map(|version| async move {
                let (group, number) = version.split_once('/').unwrap_or(("", &version));
                let asked = GroupVersion::gv(group, number);
                let answer = discovery::pinned_group(client, &asked).await;
                (version, answer)
            })
            .buffer_unordered(READ_CONCURRENCY)
            .collect()
            .await;
        let mut kinds = HashMap::new();
        for (version, answer) in answers {
            let of_version = wanted.iter().filter(|(wanted, _)| *wanted == version);
            match answer {
                Ok(group) => {
                    let served = group.recommended_resources();
                    for (_, kind) in of_version {
                        if let Some((resource, capabilities)) =
                            served.iter().find(|(resource, _)| resource.kind == *kind)
                        {
                            kinds.insert(
                                (version.clone(), kind.clone()),
                                Kind::Served {
                                    resource: resource.clone(),
                                    namespaced: capabilities.scope == Scope::Namespaced,
                                },
                            );
                        }
                    }
                }
                Err(error) if status_code(&error) == Some(404) => {}
                Err(error) => {
                    let error = plain_error(error);
                    if connection_failed(error.kind) {
                        return Err(error);
                    }
                    for key in of_version {
                        let reason = format!("API {version} did not answer: {}", error.message);
                        kinds.insert(key.clone(), Kind::Unavailable(reason));
                    }
                }
            }
        }
        for crd in crds {
            for (key, kind) in defined(crd) {
                kinds.entry(key).or_insert(kind);
            }
        }
        Ok(Self(kinds))
    }

    pub(super) fn of(&self, object: &Value) -> &Kind {
        let key = (text(object, "/apiVersion").into(), kind_of(object).into());
        self.0.get(&key).unwrap_or(&Kind::Missing)
    }

    /// `Err` says why the object cannot be found or sent.
    pub(super) fn target(&self, object: &Value, release_namespace: &str) -> Result<Target, String> {
        let (resource, namespaced) = match self.of(object) {
            Kind::Served {
                resource,
                namespaced,
            }
            | Kind::Planned {
                resource,
                namespaced,
            } => (resource.clone(), *namespaced),
            Kind::Missing => {
                return Err(format!(
                    "This cluster does not serve {} {}.",
                    text(object, "/apiVersion"),
                    kind_of(object)
                ));
            }
            Kind::Unavailable(reason) => return Err(reason.clone()),
        };
        let name = text(object, "/metadata/name");
        if name.is_empty() {
            return Err(
                "The manifest gives it no fixed name, so a review cannot name it.".to_owned(),
            );
        }
        let namespace = Some(text(object, "/metadata/namespace"))
            .filter(|namespace| !namespace.is_empty())
            .unwrap_or(release_namespace);
        validate_path_segment(name, "metadata.name").map_err(|error| error.message)?;
        if namespaced {
            validate_path_segment(namespace, "metadata.namespace")
                .map_err(|error| error.message)?;
        }
        Ok(Target {
            resource,
            namespace: namespaced.then(|| namespace.to_owned()),
            name: name.to_owned(),
        })
    }
}

/// The kinds that a CRD manifest adds.
fn defined(crd: &Value) -> Vec<((String, String), Kind)> {
    let (group, kind, plural) = (
        text(crd, "/spec/group"),
        text(crd, "/spec/names/kind"),
        text(crd, "/spec/names/plural"),
    );
    let namespaced = text(crd, "/spec/scope") == "Namespaced";
    crd.pointer("/spec/versions")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|version| version.get("name")?.as_str())
        .map(|version| {
            let resource = ApiResource::from_gvk_with_plural(
                &GroupVersionKind::gvk(group, version, kind),
                plural,
            );
            (
                (resource.api_version.clone(), kind.to_owned()),
                Kind::Planned {
                    resource,
                    namespaced,
                },
            )
        })
        .collect()
}

/// The connection itself failed, which would fail every later request too.
pub(super) fn connection_failed(kind: AppErrorKind) -> bool {
    matches!(
        kind,
        AppErrorKind::Cancelled
            | AppErrorKind::CredentialUnavailable
            | AppErrorKind::Kubeconfig
            | AppErrorKind::Network
    )
}

fn metadata_map<'a>(object: &'a mut Value, field: &str) -> Option<&'a mut Map<String, Value>> {
    let metadata = object
        .as_object_mut()?
        .entry("metadata")
        .or_insert_with(|| json!({}))
        .as_object_mut()?;
    let map = metadata.entry(field).or_insert_with(|| json!({}));
    if !map.is_object() {
        *map = json!({});
    }
    map.as_object_mut()
}

/// Gives the object the namespace it is sent to.
pub(super) fn located(object: &Value, target: &Target) -> Value {
    let mut object = object.clone();
    if let Some(metadata) = object.get_mut("metadata").and_then(Value::as_object_mut) {
        match &target.namespace {
            Some(namespace) => metadata.insert("namespace".into(), json!(namespace)),
            None => metadata.remove("namespace"),
        };
    }
    object
}

/// What Helm adds while applying. The stored manifest does not show it.
pub(super) fn marked(object: &Value, target: &Target, release: Release<'_>) -> Value {
    let mut object = located(object, target);
    if let Some(labels) = metadata_map(&mut object, "labels") {
        labels.insert(MANAGED_BY.into(), json!("Helm"));
    }
    if let Some(annotations) = metadata_map(&mut object, "annotations") {
        annotations.insert(RELEASE_NAME.into(), json!(release.name));
        annotations.insert(RELEASE_NAMESPACE.into(), json!(release.namespace));
    }
    object
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Marks {
    Ours,
    /// Another release, as `namespace/name`.
    Other(String),
    Absent,
}

pub(super) fn marks(live: &Value, release: Release<'_>) -> Marks {
    let name = annotation(live, RELEASE_NAME);
    let namespace = annotation(live, RELEASE_NAMESPACE);
    match (name, namespace) {
        (Some(name), Some(namespace)) if name == release.name && namespace == release.namespace => {
            if label(live, MANAGED_BY) == Some("Helm") {
                Marks::Ours
            } else {
                Marks::Absent
            }
        }
        (Some(name), Some(namespace)) => Marks::Other(format!("{namespace}/{name}")),
        _ => Marks::Absent,
    }
}

/// Whether the object of a hook is from this release. Helm puts no marks of its own on a hook, so the
/// labels that charts give their objects count too, and `recorded`: a stored revision of the release
/// lists this hook. Two namespaces can each have a release of this name, so labels alone prove
/// nothing in another namespace or for the cluster.
pub(super) fn is_own_hook(
    live: &Value,
    target: &Target,
    release: Release<'_>,
    recorded: bool,
) -> bool {
    match marks(live, release) {
        Marks::Ours => return true,
        Marks::Other(_) => return false,
        Marks::Absent => {}
    }
    if annotation(live, HOOK).is_none() {
        return false;
    }
    let named = |instance: &str, manager: &str| {
        label(live, instance) == Some(release.name) && label(live, manager) == Some("Helm")
    };
    let labeled = named(INSTANCE, MANAGED_BY) || named("release", "heritage");
    match target.namespace.as_deref() {
        Some(namespace) if namespace != release.namespace => false,
        Some(_) if labeled => true,
        _ => recorded && !names_another(live, release),
    }
}

/// Whether any mark that can name a release names another one. One of them is enough.
fn names_another(live: &Value, release: Release<'_>) -> bool {
    let differs = |found: Option<&str>, own: &str| found.is_some_and(|found| found != own);
    differs(annotation(live, RELEASE_NAME), release.name)
        || differs(annotation(live, RELEASE_NAMESPACE), release.namespace)
        || differs(label(live, INSTANCE), release.name)
        || differs(label(live, "release"), release.name)
}

pub(super) fn is_kept(object: &Value) -> bool {
    annotation(object, RESOURCE_POLICY)
        .is_some_and(|policy| policy.trim().eq_ignore_ascii_case("keep"))
}

pub(super) fn sort_for_uninstall(objects: &mut [Value]) {
    objects.sort_by_cached_key(|object| {
        let kind = kind_of(object);
        match UNINSTALL_ORDER.iter().position(|known| *known == kind) {
            Some(rank) => (rank, String::new()),
            None => (UNINSTALL_ORDER.len(), kind.to_owned()),
        }
    });
}
