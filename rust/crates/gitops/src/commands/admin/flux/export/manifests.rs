//! Manifests built from named fields of live objects. A field that is not named is reported, never
//! copied, because it can hold a value that does not belong in a file.
use super::super::controllers::{Controllers, DefaultAccount};
use super::super::version::Version;
use crate::commands::delivery::flux::object::FluxObject;
use crate::commands::delivery::redact::without_credentials;
use crate::commands::json::at;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

pub(super) const SOURCE_FIELDS: &[&str] = &[
    "interval",
    "url",
    "ref",
    "secretRef",
    "certSecretRef",
    "proxySecretRef",
    "serviceAccountName",
    "provider",
    "timeout",
    "ignore",
    "verify",
    "recurseSubmodules",
    "sparseCheckout",
    "layerSelector",
    "insecure",
    "bucketName",
    "endpoint",
    "region",
    "prefix",
];
pub(super) const KUSTOMIZATION_FIELDS: &[&str] = &[
    "interval",
    "retryInterval",
    "timeout",
    "path",
    "prune",
    "wait",
    "force",
    "sourceRef",
    "decryption",
    "serviceAccountName",
    "targetNamespace",
    "dependsOn",
];
const INSTANCE_FIELDS: &[&str] = &[
    "distribution",
    "components",
    "cluster",
    "sharding",
    "storage",
    "commonMetadata",
    "wait",
    "migrateResources",
    "sync",
];
/// The annotations that configure Flux Operator, such as `fluxcd.controlplane.io/reconcileEvery`.
const INSTANCE_ANNOTATIONS: &str = "fluxcd.controlplane.io/";

pub(super) struct Copied {
    pub(super) object: Value,
    /// The fields of `spec` that the copy leaves out.
    pub(super) omitted: Vec<String>,
    /// The fields with a credential in an address, which the copy leaves out.
    pub(super) redacted: Vec<String>,
}

/// `object` with only `fields` of its `spec`.
pub(super) fn copy(object: &FluxObject<'_>, fields: &[&str]) -> Copied {
    let mut spec = Map::new();
    let mut omitted = Vec::new();
    let mut redacted = Vec::new();
    for (field, value) in at(&object.data, "/spec")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
    {
        if !fields.contains(&field.as_str()) {
            omitted.push(format!("spec.{field}"));
            continue;
        }
        let mut value = value.clone();
        if redact(&mut value) {
            redacted.push(format!("spec.{field}"));
        }
        spec.insert(field.clone(), value);
    }
    let reference = &object.reference;
    Copied {
        object: json!({
            "apiVersion": reference.api_version,
            "kind": reference.kind,
            "metadata": { "name": reference.name, "namespace": reference.namespace },
            "spec": spec,
        }),
        omitted,
        redacted,
    }
}

/// Removes credentials from every text in `value`, and says whether there were any.
fn redact(value: &mut Value) -> bool {
    match value {
        Value::String(text) => {
            let safe = without_credentials(text);
            if safe == *text || is_ssh_user(text, &safe) {
                return false;
            }
            *text = safe;
            true
        }
        // Every item is visited: a short-circuit would leave the rest as they are.
        Value::Array(items) => items
            .iter_mut()
            .fold(false, |found, item| redact(item) | found),
        Value::Object(fields) => fields
            .values_mut()
            .fold(false, |found, field| redact(field) | found),
        _ => false,
    }
}

/// Whether only a user name went, as in `ssh://git@host/repo`. It is no secret, and Git over SSH
/// does not work without it.
fn is_ssh_user(text: &str, safe: &str) -> bool {
    let Some((user, address)) = text
        .strip_prefix("ssh://")
        .and_then(|rest| rest.split_once('@'))
    else {
        return false;
    };
    let plain = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.');
    user.bytes().all(plain) && safe.strip_prefix("ssh://") == Some(address)
}

/// The `FluxInstance`, with `version` in place of the one it asks for.
pub(super) fn instance(object: &FluxObject<'_>, version: Option<&Version>) -> (String, Copied) {
    let mut copied = copy(object, INSTANCE_FIELDS);
    if let Some(version) = version {
        copied.object["spec"]["distribution"]["version"] = json!(version.text);
    }
    let annotations: Map<String, Value> = object
        .metadata
        .annotations
        .iter()
        .flatten()
        .filter(|(key, _)| key.starts_with(INSTANCE_ANNOTATIONS))
        .map(|(key, value)| (key.clone(), json!(value)))
        .collect();
    if !annotations.is_empty() {
        copied.object["metadata"]["annotations"] = Value::Object(annotations);
    }
    (documents(&[&copied.object]), copied)
}

/// The names at `paths` of the Secrets an object needs, each once. Only names are read.
pub(super) fn secrets(object: &Value, paths: &[&str]) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for name in paths
        .iter()
        .filter_map(|path| at(object, path)?.as_str())
        .filter(|name| !name.is_empty())
    {
        if !names.iter().any(|known| known == name) {
            names.push(name.to_owned());
        }
    }
    names
}

/// `kustomization.yaml` with the tenant flags that run now, and the components whose flags are not
/// known.
pub(super) fn kustomization(controllers: &Controllers) -> (String, Vec<&'static str>) {
    let mut blocked = Vec::new();
    let mut remote_bases = Vec::new();
    let mut accounts: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    let mut unread = Vec::new();
    for workload in &controllers.workloads {
        let component = workload.component;
        let known = workload.refs_blocked.is_some()
            && workload.remote_bases_blocked.is_some()
            && workload.default_account.is_some();
        if !known && !unread.contains(&component) {
            unread.push(component);
        }
        if workload.refs_blocked == Some(true) {
            blocked.push(component);
        }
        if workload.remote_bases_blocked == Some(true) {
            remote_bases.push(component);
        }
        if let Some(DefaultAccount::Named(account)) = &workload.default_account {
            accounts.entry(account).or_default().push(component);
        }
    }
    let mut patches: Vec<Value> = Vec::new();
    patches.extend(patch("--no-cross-namespace-refs=true", blocked));
    patches.extend(patch("--no-remote-bases=true", remote_bases));
    for (account, components) in accounts {
        patches.extend(patch(
            &format!("--default-service-account={account}"),
            components,
        ));
    }
    let mut file = json!({
        "apiVersion": "kustomize.config.k8s.io/v1beta1",
        "kind": "Kustomization",
        "resources": ["gotk-components.yaml", "gotk-sync.yaml"],
    });
    if !patches.is_empty() {
        file["patches"] = Value::Array(patches);
    }
    (documents(&[&file]), unread)
}

/// Adds `argument` to `components`, as the Flux documentation does for a multi-tenant cluster.
fn patch(argument: &str, mut components: Vec<&str>) -> Option<Value> {
    components.sort_unstable();
    components.dedup();
    let target = match components.as_slice() {
        [] => return None,
        [only] => (*only).to_owned(),
        several => format!("({})", several.join("|")),
    };
    let operation = json!([{
        "op": "add",
        "path": "/spec/template/spec/containers/0/args/-",
        "value": argument,
    }]);
    Some(json!({
        "patch": yaml(&operation),
        "target": { "kind": "Deployment", "name": target },
    }))
}

/// One YAML file with every object in `objects`.
pub(super) fn documents(objects: &[&Value]) -> String {
    objects
        .iter()
        .map(|object| yaml(object))
        .collect::<Vec<_>>()
        .join("---\n")
}

fn yaml(value: &Value) -> String {
    // Only text, numbers, lists and maps with text keys get here, and YAML can hold all of them.
    serde_yaml::to_string(value).expect("a JSON value is valid YAML")
}
