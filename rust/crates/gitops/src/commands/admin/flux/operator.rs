//! Flux Operator objects, where the cluster serves them.
use super::objects::Objects;
use crate::commands::delivery::flux::object::FluxObject;
use crate::commands::delivery::redact::without_credentials;
use crate::commands::json::at;
use crate::models::{
    DeliveryObjectRef, FluxInstanceSummary, FluxOperatorInventory, FluxResourceSetSummary,
};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::LabelSelector;
use kube::core::{Selector, SelectorExt};
use kubecove_kube::commands::helpers::parse_inventory_id;
use serde_json::Value;
use std::collections::BTreeMap;

/// `None` when neither kind is served. An API group that did not answer is a read gap.
pub(super) fn inventory(objects: &Objects) -> Option<FluxOperatorInventory> {
    if !objects.serves("FluxInstance") && !objects.serves("ResourceSet") {
        return None;
    }
    Some(FluxOperatorInventory {
        instances: objects.of("FluxInstance").iter().map(instance).collect(),
        resource_sets: objects
            .of("ResourceSet")
            .iter()
            .map(|set| resource_set(objects, set))
            .collect(),
    })
}

fn instance(object: &FluxObject<'_>) -> FluxInstanceSummary {
    let (ready, message) = ready(object);
    FluxInstanceSummary {
        object: object.reference.clone(),
        requested_version: owned(object, "/spec/distribution/version"),
        applied_revision: owned(object, "/status/lastAppliedRevision"),
        components: components(object),
        sync: object.text("/spec/sync/url").map(without_credentials),
        ready,
        message,
    }
}

/// The components that run, or the requested ones before the first reconciliation.
fn components(object: &FluxObject<'_>) -> Vec<String> {
    let running: Vec<String> = items(object, "/status/components")
        .iter()
        .filter_map(|component| component.get("name")?.as_str())
        .map(str::to_owned)
        .collect();
    if !running.is_empty() {
        return running;
    }
    items(object, "/spec/components")
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

fn resource_set(objects: &Objects, set: &FluxObject<'_>) -> FluxResourceSetSummary {
    let (ready, message) = ready(set);
    let mut input_providers: Vec<DeliveryObjectRef> = Vec::new();
    for source in items(set, "/spec/inputsFrom") {
        for provider in providers(objects, set, source) {
            if !input_providers.contains(&provider) {
                input_providers.push(provider);
            }
        }
    }
    FluxResourceSetSummary {
        object: set.reference.clone(),
        input_providers,
        inline_inputs: items(set, "/spec/inputs").len(),
        generated: items(set, "/status/inventory/entries")
            .iter()
            .filter_map(|entry| generated(&set.reference.cluster, entry))
            .collect(),
        ready,
        message,
    }
}

/// The input providers one `inputsFrom` entry selects, by name or by label, in the namespace of
/// the `ResourceSet`.
fn providers(objects: &Objects, set: &FluxObject<'_>, source: &Value) -> Vec<DeliveryObjectRef> {
    let kind = "ResourceSetInputProvider";
    let namespace = set.reference.namespace.as_deref().unwrap_or_default();
    if let Some(name) = source.get("name").and_then(Value::as_str) {
        return vec![objects.reference(kind, namespace, name)];
    }
    let Some(selector) = source
        .get("selector")
        .and_then(|selector| serde_json::from_value::<LabelSelector>(selector.clone()).ok())
        .and_then(|selector| Selector::try_from(selector).ok())
    else {
        return Vec::new();
    };
    let unlabelled = BTreeMap::new();
    objects
        .of(kind)
        .iter()
        .filter(|provider| provider.reference.namespace.as_deref() == Some(namespace))
        .filter(|provider| {
            selector.matches(provider.metadata.labels.as_ref().unwrap_or(&unlabelled))
        })
        .map(|provider| provider.reference.clone())
        .collect()
}

fn generated(cluster: &str, entry: &Value) -> Option<DeliveryObjectRef> {
    let (namespace, name, group, kind) = parse_inventory_id(entry.get("id")?.as_str()?)?;
    let version = entry.get("v").and_then(Value::as_str);
    Some(DeliveryObjectRef {
        cluster: cluster.to_owned(),
        api_version: version.map(|version| {
            if group.is_empty() {
                version.to_owned()
            } else {
                format!("{group}/{version}")
            }
        }),
        kind,
        namespace,
        name,
        uid: None,
    })
}

/// `None` while the operator works, or when the report is about an older spec.
fn ready(object: &FluxObject<'_>) -> (Option<bool>, Option<String>) {
    let Some(condition) = object.ready() else {
        return (None, None);
    };
    let current = condition.covers_spec() != Some(false);
    let ready = if condition.is("True") {
        Some(true)
    } else if condition.is("False") {
        Some(false)
    } else {
        None
    };
    let message = (!condition.message.is_empty()).then(|| condition.message.to_string());
    (ready.filter(|_| current), message)
}

fn items<'a>(object: &'a FluxObject<'_>, path: &str) -> &'a [Value] {
    at(&object.data, path)
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

fn owned(object: &FluxObject<'_>, path: &str) -> Option<String> {
    object.text(path).map(str::to_owned)
}
