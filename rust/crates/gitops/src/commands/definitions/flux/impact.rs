//! What a change reaches: consumers of a source, readers of delivered values, dependents and the
//! automation around images and notifications.
use super::catalogue::Catalogue;
use super::links::{self, Role};
use super::{Key, array, automation, joined, text};
use crate::commands::delivery::declared;
use crate::commands::flux::inventory;
use crate::models::{
    DefinitionEffect, DefinitionPartial, DefinitionPartialKind, DeliveryObjectRef,
};
use kube::api::DynamicObject;
use kubecove_kube::commands::helpers::parse_inventory_id;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};

/// Settings that decide when and how Flux works, but not what it delivers.
const TIMING: &[&str] = &[
    "interval",
    "retryInterval",
    "timeout",
    "suspend",
    "secretRef",
    "certSecretRef",
    "proxySecretRef",
    "serviceAccountName",
    "passCredentials",
    "wait",
    "healthChecks",
    "healthCheckExprs",
    "dependsOn",
    "deletionPolicy",
    "force",
    "uninstall",
    "maxHistory",
    "eventSeverity",
];

pub(super) struct Affected {
    pub(super) effect: DefinitionEffect,
    pub(super) reason: String,
}

#[derive(Default)]
pub(super) struct Impact {
    pub(super) affected: BTreeMap<Key, Affected>,
    pub(super) gaps: Vec<DefinitionPartial>,
}

/// How a change of the definition itself reaches others.
pub(super) fn effect(before: Option<&DynamicObject>, after: &DynamicObject) -> DefinitionEffect {
    let Some(before) = before else {
        return DefinitionEffect::Changed;
    };
    // Labels decide which automation covers a policy.
    let labels = Key::of(after).kind != "ImagePolicy"
        || before
            .metadata
            .labels
            .as_ref()
            .filter(|labels| !labels.is_empty())
            == after
                .metadata
                .labels
                .as_ref()
                .filter(|labels| !labels.is_empty());
    if labels && content(before) == content(after) {
        DefinitionEffect::Unchanged
    } else {
        DefinitionEffect::Changed
    }
}

fn content(object: &DynamicObject) -> BTreeMap<&str, &Value> {
    object
        .data
        .get("spec")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .map(|(key, value)| (key.as_str(), value))
        .filter(|(key, _)| !TIMING.contains(key))
        .collect()
}

/// A stronger effect replaces a weaker one that was found first.
fn strength(effect: DefinitionEffect) -> u8 {
    match effect {
        DefinitionEffect::Changed => 2,
        DefinitionEffect::Unknown => 1,
        _ => 0,
    }
}

/// Follows every link from `starts`, which are left out of the result.
pub(super) fn follow(catalogue: &Catalogue, starts: &[(Key, DefinitionEffect)]) -> Impact {
    let mut impact = Impact::default();
    let readers = Readers::new(catalogue);
    let mut queue: VecDeque<(Key, DefinitionEffect)> = starts.iter().cloned().collect();
    while let Some((key, effect)) = queue.pop_front() {
        for (reached, effect, reason) in step(catalogue, &readers, &key, effect, &mut impact.gaps) {
            if starts.iter().any(|(start, _)| *start == reached) {
                continue;
            }
            let known = impact.affected.get(&reached);
            if known.is_some_and(|known| strength(known.effect) >= strength(effect)) {
                continue;
            }
            queue.push_back((reached.clone(), effect));
            impact.affected.insert(reached, Affected { effect, reason });
        }
    }
    impact
}

impl Impact {
    /// Adds what only `earlier` reached, such as a consumer that the draft moves away.
    pub(super) fn merge(&mut self, earlier: Self) {
        for (key, found) in earlier.affected {
            let known = self.affected.get(&key);
            if known.is_none_or(|known| strength(known.effect) < strength(found.effect)) {
                self.affected.insert(key, found);
            }
        }
        for gap in earlier.gaps {
            if !self.gaps.contains(&gap) {
                self.gaps.push(gap);
            }
        }
    }
}

type Reached = (Key, DefinitionEffect, String);

fn step(
    catalogue: &Catalogue,
    readers: &Readers,
    key: &Key,
    effect: DefinitionEffect,
    gaps: &mut Vec<DefinitionPartial>,
) -> Vec<Reached> {
    let title = key.title();
    match key.kind.as_str() {
        "GitRepository" | "OCIRepository" | "HelmRepository" | "HelmChart" | "Bucket"
        | "ExternalArtifact" => consumers(catalogue, key, effect, gaps),
        "Kustomization" | "HelmRelease" => {
            let mut reached = readers.dependents(key);
            if effect != DefinitionEffect::Unchanged
                && let Some(object) = catalogue.get(key)
            {
                reached.extend(readers.of_delivered(catalogue, object, &title));
            }
            reached
        }
        "ImageRepository" => catalogue
            .of_kind("ImagePolicy")
            .filter(|policy| {
                links::of(policy)
                    .iter()
                    .any(|link| link.role == Role::Uses && link.target == *key)
            })
            .map(|policy| {
                (
                    Key::of(policy),
                    effect,
                    format!("Selects a tag from {title}."),
                )
            })
            .collect(),
        "ImagePolicy" => {
            let Some(policy) = catalogue.get(key) else {
                return Vec::new();
            };
            catalogue
                .of_kind("ImageUpdateAutomation")
                .filter(|found| automation::covers(found, policy) != Some(false))
                .map(|found| {
                    let effect = match automation::covers(found, policy) {
                        Some(_) => effect,
                        None => DefinitionEffect::Unknown,
                    };
                    (
                        Key::of(found),
                        effect,
                        format!("Commits the tag that {title} selects."),
                    )
                })
                .collect()
        }
        "ImageUpdateAutomation" => catalogue
            .get(key)
            .filter(|_| effect != DefinitionEffect::Unchanged)
            .and_then(|found| automation::deployed_source(catalogue, found))
            .map_or_default(|(source, branch)| {
                let reason = format!("{title} can commit to {branch}, which this source follows.");
                vec![(source, DefinitionEffect::Unknown, reason)]
            }),
        "Provider" => catalogue
            .of_kind("Alert")
            .filter(|alert| {
                links::of(alert)
                    .iter()
                    .any(|link| link.role == Role::Uses && link.target == *key)
            })
            .map(|alert| (Key::of(alert), effect, format!("Sends through {title}.")))
            .collect(),
        _ => Vec::new(),
    }
}

fn consumers(
    catalogue: &Catalogue,
    key: &Key,
    effect: DefinitionEffect,
    gaps: &mut Vec<DefinitionPartial>,
) -> Vec<Reached> {
    let source = DeliveryObjectRef {
        // One context is read, so its name tells nothing apart here.
        cluster: String::new(),
        api_version: None,
        kind: key.kind.clone(),
        namespace: Some(key.namespace.clone()),
        name: key.name.clone(),
        uid: None,
    };
    let found = declared(&source, catalogue.objects());
    gaps.extend(found.gaps.into_iter().map(|gap| DefinitionPartial {
        kind: DefinitionPartialKind::Truncated,
        message: format!("{}: {}", key.title(), gap.message),
        object: None,
    }));
    found
        .consumers
        .into_iter()
        .map(|consumer| {
            let own = Key::new(
                &consumer.object.kind,
                consumer.object.namespace.as_deref().unwrap_or_default(),
                &consumer.object.name,
            );
            let via = Key::new(
                &consumer.via.kind,
                consumer.via.namespace.as_deref().unwrap_or_default(),
                &consumer.via.name,
            );
            let path = catalogue
                .get(&own)
                .filter(|_| own.kind == "Kustomization")
                .map_or_default(|object| format!("{} from ", path(object)));
            let reason = if effect == DefinitionEffect::Unchanged {
                format!("Uses {path}{}. Its content stays the same.", via.title())
            } else {
                format!("Takes {path}{}.", via.title())
            };
            (own, effect, reason)
        })
        .collect()
}

/// The directory a `Kustomization` builds, written the same way for equal directories.
pub(super) fn path(object: &DynamicObject) -> String {
    let path = text(&object.data, "/spec/path").unwrap_or("./");
    let path = path.trim_start_matches("./").trim_matches('/');
    if path.is_empty() || path == "." {
        "./".into()
    } else {
        format!("./{path}")
    }
}

/// Who reads a value or waits for an object, by what it names.
struct Readers {
    values: HashMap<Key, Vec<Key>>,
    waiting: HashMap<Key, Vec<Key>>,
}

impl Readers {
    fn new(catalogue: &Catalogue) -> Self {
        let mut readers = Self {
            values: HashMap::new(),
            waiting: HashMap::new(),
        };
        for kind in ["Kustomization", "HelmRelease"] {
            for object in catalogue.of_kind(kind) {
                for link in links::of(object) {
                    let map = match link.role {
                        Role::Values | Role::Substitution => &mut readers.values,
                        Role::Dependency => &mut readers.waiting,
                        _ => continue,
                    };
                    map.entry(link.target).or_default().push(Key::of(object));
                }
            }
        }
        readers
    }

    fn dependents(&self, key: &Key) -> Vec<Reached> {
        self.waiting
            .get(key)
            .into_iter()
            .flatten()
            .map(|waiting| {
                let reason = format!(
                    "Waits until {} is ready. Its own content stays the same.",
                    key.title()
                );
                (waiting.clone(), DefinitionEffect::Unchanged, reason)
            })
            .collect()
    }

    /// What `owner` delivered last can change with it: shared values and other Flux definitions.
    fn of_delivered(
        &self,
        catalogue: &Catalogue,
        owner: &DynamicObject,
        title: &str,
    ) -> Vec<Reached> {
        // Names on another cluster say nothing about objects here.
        if links::remote(owner) {
            return Vec::new();
        }
        let mut reached = Vec::new();
        for entry in inventory(&owner.data) {
            let Some((namespace, name, group, kind)) = parse_inventory_id(&entry.id) else {
                continue;
            };
            let delivered = Key::new(&kind, namespace.as_deref().unwrap_or_default(), &name);
            if group.is_empty() {
                for reader in self.values.get(&delivered).into_iter().flatten() {
                    let reason = format!(
                        "Reads {}, which {title} delivers. Its new values were not rendered.",
                        delivered.title()
                    );
                    reached.push((reader.clone(), DefinitionEffect::Unknown, reason));
                }
            } else if group.ends_with(".fluxcd.io") && catalogue.get(&delivered).is_some() {
                let reason = format!("{title} delivers it. Its new definition was not rendered.");
                reached.push((delivered, DefinitionEffect::Unknown, reason));
            }
        }
        reached
    }
}

/// The step in which each object reconciles, from 1. `Err` names objects that wait for each other.
pub(super) fn ranks(
    catalogue: &Catalogue,
    keys: &BTreeSet<Key>,
) -> Result<BTreeMap<Key, usize>, String> {
    let mut ranks = BTreeMap::new();
    let mut open = Vec::new();
    for key in keys {
        rank(catalogue, keys, key, &mut ranks, &mut open)?;
    }
    Ok(ranks)
}

fn rank(
    catalogue: &Catalogue,
    keys: &BTreeSet<Key>,
    key: &Key,
    ranks: &mut BTreeMap<Key, usize>,
    open: &mut Vec<Key>,
) -> Result<usize, String> {
    if let Some(known) = ranks.get(key) {
        return Ok(*known);
    }
    if let Some(at) = open.iter().position(|waiting| waiting == key) {
        return Err(joined(open[at..].iter().map(Key::title)));
    }
    open.push(key.clone());
    let mut before = 0;
    let names = catalogue.get(key).map_or_default(links::of);
    for link in names {
        let ordered = matches!(link.role, Role::Content | Role::Dependency | Role::Uses);
        if ordered && keys.contains(&link.target) {
            before = before.max(rank(catalogue, keys, &link.target, ranks, open)?);
        }
    }
    open.pop();
    ranks.insert(key.clone(), before + 1);
    Ok(before + 1)
}

/// `Kustomizations` that build the same directory of the same source, besides `own`.
pub(super) fn overlay_siblings<'a>(
    catalogue: &'a Catalogue,
    own: &Key,
    object: &DynamicObject,
) -> Vec<&'a DynamicObject> {
    let source = |object: &DynamicObject| {
        links::of(object)
            .into_iter()
            .find(|link| link.role == Role::Content)
            .map(|link| link.target)
    };
    let (wanted, directory) = (source(object), path(object));
    if wanted.is_none() {
        return Vec::new();
    }
    catalogue
        .of_kind("Kustomization")
        .filter(|other| {
            Key::of(other) != *own && path(other) == directory && source(other) == wanted
        })
        .collect()
}

/// Names of the variables that `spec.postBuild.substitute` sets.
pub(super) fn inline_variables(object: &DynamicObject) -> BTreeSet<String> {
    object
        .data
        .pointer("/spec/postBuild/substitute")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .map(|(name, _)| name.clone())
        .collect()
}

/// The names in `spec.<field>`, for facts.
pub(super) fn names(object: &DynamicObject, field: &str) -> Vec<String> {
    array(&object.data, &format!("/spec/{field}"))
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}
