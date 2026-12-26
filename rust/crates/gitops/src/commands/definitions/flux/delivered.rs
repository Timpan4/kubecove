//! The objects that a definition delivered, and what its deletion does to each of them. The rules
//! follow the finalizers of kustomize-controller and helm-controller.
use super::super::live::{Reader, unread};
use super::catalogue::Catalogue;
use super::links::remote;
use super::{Key, is_workload, set, text};
use crate::commands::flux::inventory;
use crate::models::{AppError, DefinitionPartial, DefinitionPartialKind, PlanObjectRef};
use kube::api::{ApiResource, DynamicObject, ObjectMeta};
use kubecove_kube::commands::discover_resources;
use kubecove_kube::commands::helpers::{parse_inventory_id, validate_path_segment};
use kubecove_kube::commands::list_projection::bounded_join_all;
use std::collections::BTreeSet;

/// Objects whose metadata is read. The rest are listed without their exceptions.
const MAX_READ: usize = 200;
const CONCURRENT_READS: usize = 8;
const FINALIZER: &str = "finalizers.fluxcd.io";
const KUSTOMIZE: &str = "kustomize.toolkit.fluxcd.io";

pub(super) struct Delivered {
    pub(super) object: PlanObjectRef,
    pub(super) uid: Option<String>,
    /// Why it stays. `None` when the deletion removes it.
    pub(super) kept: Option<String>,
}

#[derive(Default)]
pub(super) struct Deliveries {
    pub(super) objects: Vec<Delivered>,
    pub(super) gaps: Vec<DefinitionPartial>,
}

/// Whether the controller gets to clean up after this definition at all.
pub(super) fn cleans_up(object: &DynamicObject) -> bool {
    let finalizers = object.metadata.finalizers.as_deref().unwrap_or_default();
    finalizers.iter().any(|finalizer| finalizer == FINALIZER)
}

/// Why deleting this definition keeps everything it delivered. `None` when it removes them.
pub(super) fn keeps_all(object: &DynamicObject) -> Option<String> {
    let title = Key::of(object).title();
    if !cleans_up(object) {
        return Some(format!("{title} has no Flux finalizer"));
    }
    if set(object, "/spec/suspend") {
        return Some(format!("{title} is suspended"));
    }
    if Key::of(object).kind != "Kustomization" {
        return None;
    }
    match text(&object.data, "/spec/deletionPolicy").unwrap_or("MirrorPrune") {
        "Delete" | "WaitForTermination" => None,
        "MirrorPrune" if set(object, "/spec/prune") => None,
        "MirrorPrune" => Some(format!("{title} does not prune")),
        policy => Some(format!("{title} has the deletion policy {policy}")),
    }
}

/// What a deletion of `owner` with everything it delivered does, also through Flux definitions
/// that go away with it. The policy of `owner` itself is left to the caller.
pub(super) async fn read(
    reader: &Reader,
    catalogue: &Catalogue,
    owner: &DynamicObject,
) -> Result<Deliveries, AppError> {
    let mut all = Deliveries::default();
    let mut seen = BTreeSet::from([Key::of(owner)]);
    let mut waiting = vec![(owner.clone(), None)];
    while let Some((owner, kept)) = waiting.pop() {
        let budget = MAX_READ.saturating_sub(all.objects.len());
        let found = one(reader, &owner, kept, budget).await?;
        for delivered in &found.objects {
            let key = Key::from(&delivered.object);
            // A name on another cluster is not the object with that name here.
            let nested = delivered.kept.is_none() && is_workload(&key.kind) && !remote(&owner);
            if nested && seen.insert(key.clone()) {
                match catalogue.get(&key) {
                    Some(object) => waiting.push((object.clone(), keeps_all(object))),
                    None => all.gaps.push(gap(
                        DefinitionPartialKind::Unreadable,
                        format!("What {} delivered is not known.", key.title()),
                    )),
                }
            }
        }
        all.objects.extend(found.objects);
        all.gaps.extend(found.gaps);
    }
    Ok(all)
}

fn gap(kind: DefinitionPartialKind, message: String) -> DefinitionPartial {
    DefinitionPartial {
        kind,
        message,
        object: None,
    }
}

async fn one(
    reader: &Reader,
    owner: &DynamicObject,
    kept: Option<String>,
    budget: usize,
) -> Result<Deliveries, AppError> {
    let mut found = Deliveries::default();
    let own = Key::of(owner);
    let title = own.title();
    let entries = inventory(&owner.data);
    let reported = owner
        .data
        .pointer("/status/inventory/entries")
        .and_then(serde_json::Value::as_array)
        .map(Vec::len);
    // Nothing was delivered before the first reconcile, and then there is no status either.
    if reported.is_none() && owner.data.get("status").is_some() {
        found.gaps.push(gap(
            DefinitionPartialKind::Unreadable,
            format!("{title} reports no inventory, so the objects it delivered are not listed."),
        ));
    }
    if reported.is_some_and(|total| total > entries.len()) {
        found.gaps.push(gap(
            DefinitionPartialKind::Truncated,
            format!("{title} delivered more objects than are listed."),
        ));
    }
    let mut objects = Vec::with_capacity(entries.len());
    for entry in &entries {
        let Some((namespace, name, group, kind)) = parse_inventory_id(&entry.id) else {
            found.gaps.push(gap(
                DefinitionPartialKind::Unreadable,
                format!("An inventory entry of {title} could not be read."),
            ));
            continue;
        };
        let version = entry.version.as_deref().unwrap_or("v1");
        objects.push((
            group.clone(),
            PlanObjectRef {
                api_version: if group.is_empty() {
                    version.to_owned()
                } else {
                    format!("{group}/{version}")
                },
                kind,
                namespace,
                name,
            },
        ));
    }
    // Policy settles it for every object, and names on another cluster are not here.
    let elsewhere = remote(owner);
    if kept.is_some() || elsewhere {
        if elsewhere && !objects.is_empty() && kept.is_none() {
            found.gaps.push(gap(
                DefinitionPartialKind::Unreadable,
                format!("{title} delivers to another cluster, so exceptions there are not known."),
            ));
        }
        found
            .objects
            .extend(objects.into_iter().map(|(_, object)| Delivered {
                object,
                uid: None,
                kept: kept.clone(),
            }));
        return Ok(found);
    }
    let groups: BTreeSet<&str> = objects.iter().map(|(group, _)| group.as_str()).collect();
    let groups: Vec<&str> = groups.into_iter().collect();
    let resources: Vec<ApiResource> = if groups.is_empty() {
        Vec::new()
    } else {
        match discover_resources(&reader.client, &groups).await {
            Ok(discovered) => discovered
                .resources
                .into_iter()
                .map(|(resource, _)| resource)
                .collect(),
            Err(error) => {
                let what = format!("The kinds that {title} delivered");
                found.gaps.push(unread(error, &what, None)?);
                Vec::new()
            }
        }
    };
    if objects.len() > budget {
        found.gaps.push(gap(
            DefinitionPartialKind::Truncated,
            format!("Only {budget} objects of {title} were checked for exceptions."),
        ));
    }
    let reads: Vec<_> = objects
        .into_iter()
        .enumerate()
        .map(|(index, (group, object))| {
            let resource = resources
                .iter()
                .find(|resource| resource.group == group && resource.kind == object.kind)
                .filter(|_| index < budget);
            look_up(reader, resource, object, index < budget)
        })
        .collect();
    for read in bounded_join_all(reads, CONCURRENT_READS).await {
        let (object, state) = read?;
        match state {
            State::Gone => {}
            State::Found(metadata) => found.objects.push(Delivered {
                kept: exception(&own, &object.kind, &metadata),
                uid: metadata.uid,
                object,
            }),
            State::Unread(gap) => {
                found.gaps.extend(gap);
                found.objects.push(Delivered {
                    object,
                    uid: None,
                    kept: None,
                });
            }
        }
    }
    Ok(found)
}

enum State {
    Gone,
    Found(Box<ObjectMeta>),
    /// Without a gap when the budget already explains it.
    Unread(Option<DefinitionPartial>),
}

async fn look_up(
    reader: &Reader,
    resource: Option<&ApiResource>,
    object: PlanObjectRef,
    counted: bool,
) -> Result<(PlanObjectRef, State), AppError> {
    let title = Key::from(&object).title();
    let named = validate_path_segment(&object.name, "resource name").is_ok()
        && object
            .namespace
            .as_deref()
            .is_none_or(|namespace| validate_path_segment(namespace, "namespace").is_ok());
    let Some(resource) = resource.filter(|_| named) else {
        let gap = counted.then(|| {
            gap(
                DefinitionPartialKind::Unreadable,
                format!("{title}: this cluster does not serve it now."),
            )
        });
        return Ok((object, State::Unread(gap)));
    };
    let read = reader
        .api(resource, object.namespace.as_deref())
        .get_metadata_opt(&object.name)
        .await;
    let state = match read {
        Ok(None) => State::Gone,
        Ok(Some(found)) => State::Found(Box::new(found.metadata)),
        Err(error) => State::Unread(Some(unread(error.into(), &title, Some(object.clone()))?)),
    };
    Ok((object, state))
}

/// Why the controller leaves this one object alone when it removes the rest.
fn exception(owner: &Key, kind: &str, metadata: &ObjectMeta) -> Option<String> {
    let label = |key: &str| metadata.labels.as_ref()?.get(key).map(String::as_str);
    let annotation = |key: &str| metadata.annotations.as_ref()?.get(key).map(String::as_str);
    if owner.kind == "HelmRelease" {
        if annotation("helm.sh/resource-policy").is_some_and(|policy| policy.trim() == "keep") {
            return Some("The annotation helm.sh/resource-policy keeps it".into());
        }
        // Helm marks what a template made. It never deletes from the crds directory of a chart.
        let crd =
            kind == "CustomResourceDefinition" && annotation("meta.helm.sh/release-name").is_none();
        return crd.then(|| "Helm does not remove CRDs of a chart".to_owned());
    }
    for (setting, value) in [
        ("prune", "disabled"),
        ("reconcile", "disabled"),
        ("ssa", "ignore"),
    ] {
        let key = format!("{KUSTOMIZE}/{setting}");
        if [label(&key), annotation(&key)]
            .into_iter()
            .flatten()
            .any(|found| found.eq_ignore_ascii_case(value))
        {
            return Some(format!("{key} is set to {value}"));
        }
    }
    let labeled = label(&format!("{KUSTOMIZE}/name")) == Some(owner.name.as_str())
        && label(&format!("{KUSTOMIZE}/namespace")) == Some(owner.namespace.as_str());
    (!labeled).then(|| "It no longer carries the labels of this Kustomization".to_owned())
}
