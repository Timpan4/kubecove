//! What one Flux object names: sources, dependencies, accounts, credentials and values.
use super::{Key, array, text};
use kube::api::DynamicObject;
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Role {
    /// Content comes from it: a source, a chart or an included repository.
    Content,
    /// `spec.dependsOn`.
    Dependency,
    Account,
    /// A Secret that only Flux reads.
    Credential,
    Values,
    Substitution,
    /// The `ImageRepository` of a policy or the Provider of an Alert.
    Uses,
}

#[derive(Debug, Clone)]
pub(super) struct Link {
    pub(super) role: Role,
    /// Such as `spec.sourceRef`.
    pub(super) field: String,
    pub(super) target: Key,
    pub(super) optional: bool,
    /// The key inside a `ConfigMap` or Secret that `valuesFrom` reads.
    pub(super) key: Option<String>,
}

const CREDENTIALS: &[&str] = &[
    "secretRef",
    "certSecretRef",
    "proxySecretRef",
    "verify/secretRef",
    "sts/secretRef",
    "sts/certSecretRef",
    "decryption/secretRef",
    "kubeConfig/secretRef",
    "chart/spec/verify/secretRef",
    "git/commit/signingKey/secretRef",
];
const ACCOUNTS: &[&str] = &["serviceAccountName", "decryption/serviceAccountName"];

pub(super) fn of(object: &DynamicObject) -> Vec<Link> {
    let own = Key::of(object);
    let mut links = Vec::new();
    let mut add = |role, field: &str, kind: &str, namespace: Option<&str>, name: &str| {
        links.push(Link {
            role,
            field: format!("spec.{}", field.replace('/', ".")),
            target: Key::new(kind, namespace.unwrap_or(&own.namespace), name),
            optional: false,
            key: None,
        });
    };
    let spec = |field: &str| text(&object.data, &format!("/spec/{field}"));

    for (field, default) in [
        ("sourceRef", "GitRepository"),
        ("chartRef", "HelmChart"),
        ("chart/spec/sourceRef", "HelmRepository"),
    ] {
        if let Some(name) = spec(&format!("{field}/name")) {
            let kind = spec(&format!("{field}/kind")).unwrap_or(default);
            let namespace = spec(&format!("{field}/namespace"));
            add(Role::Content, field, kind, namespace, name);
        }
    }
    for (field, kind) in [
        ("imageRepositoryRef", "ImageRepository"),
        ("providerRef", "Provider"),
    ] {
        if let Some(name) = spec(&format!("{field}/name")) {
            let namespace = spec(&format!("{field}/namespace"));
            add(Role::Uses, field, kind, namespace, name);
        }
    }
    for field in CREDENTIALS {
        if let Some(name) = spec(&format!("{field}/name")) {
            add(Role::Credential, field, "Secret", None, name);
        }
    }
    if let Some(name) = spec("kubeConfig/configMapRef/name") {
        add(
            Role::Credential,
            "kubeConfig/configMapRef",
            "ConfigMap",
            None,
            name,
        );
    }
    for field in ACCOUNTS {
        // With a kubeconfig the first account is on the other cluster.
        let elsewhere = *field == "serviceAccountName" && remote(object);
        if let Some(name) = spec(field).filter(|_| !elsewhere) {
            add(Role::Account, field, "ServiceAccount", None, name);
        }
    }
    for (index, item) in array(&object.data, "/spec/include").iter().enumerate() {
        if let Some(name) = text(item, "/repository/name") {
            let field = format!("include[{index}].repository");
            add(Role::Content, &field, "GitRepository", None, name);
        }
    }
    for (index, item) in array(&object.data, "/spec/dependsOn").iter().enumerate() {
        if let Some(name) = text(item, "/name") {
            let field = format!("dependsOn[{index}]");
            let namespace = text(item, "/namespace");
            add(Role::Dependency, &field, &own.kind, namespace, name);
        }
    }
    links.extend(inputs(
        object,
        &own,
        Role::Values,
        "valuesFrom",
        Some("values.yaml"),
    ));
    links.extend(inputs(
        object,
        &own,
        Role::Substitution,
        "postBuild/substituteFrom",
        None,
    ));
    links
}

/// `ConfigMaps` and Secrets that hold chart values or substitutions. Always in the own namespace.
fn inputs(
    object: &DynamicObject,
    own: &Key,
    role: Role,
    field: &str,
    default_key: Option<&str>,
) -> Vec<Link> {
    array(&object.data, &format!("/spec/{field}"))
        .iter()
        .enumerate()
        .filter_map(|(index, item)| {
            Some(Link {
                role,
                field: format!("spec.{}[{index}]", field.replace('/', ".")),
                target: Key::new(text(item, "/kind")?, &own.namespace, text(item, "/name")?),
                optional: item.get("optional").and_then(Value::as_bool) == Some(true),
                key: default_key
                    .map(|default| text(item, "/valuesKey").unwrap_or(default).to_string()),
            })
        })
        .collect()
}

/// Whether Flux delivers it to another cluster, where nothing is read.
pub(super) fn remote(object: &DynamicObject) -> bool {
    object
        .data
        .pointer("/spec/kubeConfig")
        .is_some_and(|value| !value.is_null())
}
