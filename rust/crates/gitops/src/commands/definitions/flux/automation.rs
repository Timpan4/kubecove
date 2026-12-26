//! Image policies, update automation and notifications: what they select and which branches they
//! write.
use super::super::{Reach, fact};
use super::catalogue::Catalogue;
use super::links::{self, Role};
use super::{Key, array, joined, text};
use k8s_openapi::apimachinery::pkg::apis::meta::v1::LabelSelector;
use kube::api::DynamicObject;
use kube::core::{Selector, SelectorExt};
use serde_json::Value;

const MAX_NAMED: usize = 20;

/// Whether `automation` updates images for `policy`. `None` when its selector cannot be read.
pub(super) fn covers(automation: &DynamicObject, policy: &DynamicObject) -> Option<bool> {
    if automation.metadata.namespace != policy.metadata.namespace {
        return Some(false);
    }
    let selector = match automation.data.pointer("/spec/policySelector") {
        None | Some(Value::Null) => Selector::default(),
        Some(value) => serde_json::from_value::<LabelSelector>(value.clone())
            .ok()?
            .try_into()
            .ok()?,
    };
    Some(selector.matches(&policy.metadata.labels.clone().unwrap_or_default()))
}

/// The branch a source follows. `None` when it follows a tag, commit or version.
fn followed(source: &DynamicObject) -> Option<String> {
    let fixed = ["commit", "name", "semver", "tag"]
        .iter()
        .any(|field| text(&source.data, &format!("/spec/ref/{field}")).is_some());
    // source-controller's default.
    (!fixed).then(|| {
        text(&source.data, "/spec/ref/branch")
            .unwrap_or("master")
            .to_owned()
    })
}

fn source_of<'a>(
    catalogue: &'a Catalogue,
    automation: &DynamicObject,
) -> Option<(Key, &'a DynamicObject)> {
    let link = links::of(automation)
        .into_iter()
        .find(|link| link.role == Role::Content)?;
    let source = catalogue.get(&link.target)?;
    Some((link.target, source))
}

fn read_branch(catalogue: &Catalogue, automation: &DynamicObject) -> Option<String> {
    if automation.data.pointer("/spec/git/checkout/ref").is_some() {
        text(&automation.data, "/spec/git/checkout/ref/branch").map(str::to_owned)
    } else {
        source_of(catalogue, automation).and_then(|(_, source)| followed(source))
    }
}

fn written_branch(catalogue: &Catalogue, automation: &DynamicObject) -> Option<String> {
    text(&automation.data, "/spec/git/push/branch")
        .map(str::to_owned)
        .or_else(|| read_branch(catalogue, automation))
}

/// The source whose own branch receives the commits, so that Flux deploys them without a review.
pub(super) fn deployed_source(
    catalogue: &Catalogue,
    automation: &DynamicObject,
) -> Option<(Key, String)> {
    let (key, source) = source_of(catalogue, automation)?;
    let branch = written_branch(catalogue, automation)?;
    (followed(source)? == branch).then_some((key, branch))
}

/// The objects and branches that the definition can change.
pub(super) fn describe(catalogue: &Catalogue, object: &DynamicObject, reach: &mut Reach) {
    let key = Key::of(object);
    let title = key.title();
    let mut add = |label: &str, value: String| {
        reach.inputs.push(fact(&format!("{title} {label}"), value));
    };
    let unknown = || "Not known".to_owned();
    match key.kind.as_str() {
        "ImageUpdateAutomation" => {
            add(
                "reads branch",
                read_branch(catalogue, object).unwrap_or_else(unknown),
            );
            add(
                "writes branch",
                written_branch(catalogue, object).unwrap_or_else(unknown),
            );
            if let Some(refspec) = text(&object.data, "/spec/git/push/refspec") {
                add("also pushes to", refspec.to_owned());
            }
            add(
                "updates path",
                text(&object.data, "/spec/update/path")
                    .unwrap_or("./")
                    .to_owned(),
            );
            let policies: Vec<String> = catalogue
                .of_kind("ImagePolicy")
                .filter(|policy| covers(object, policy) == Some(true))
                .map(|policy| Key::of(policy).name)
                .collect();
            add("uses policies", listed(policies));
        }
        "Alert" => add("watches", selected(catalogue, object, "eventSources")),
        "Receiver" => add("can reconcile", selected(catalogue, object, "resources")),
        _ => {}
    }
}

/// The objects that `spec.<field>` names, with the matches of a wildcard.
fn selected(catalogue: &Catalogue, object: &DynamicObject, field: &str) -> String {
    let own = Key::of(object);
    let mut names = Vec::new();
    for item in array(&object.data, &format!("/spec/{field}")) {
        let (Some(kind), Some(name)) = (text(item, "/kind"), text(item, "/name")) else {
            continue;
        };
        let namespace = text(item, "/namespace").unwrap_or(&own.namespace);
        if name != "*" {
            let key = Key::new(kind, namespace, name);
            let missing = catalogue.covers(kind) && catalogue.get(&key).is_none();
            names.push(if missing {
                format!("{} (does not exist)", key.title())
            } else {
                key.title()
            });
            continue;
        }
        let wanted = item.get("matchLabels").and_then(Value::as_object);
        names.extend(
            catalogue
                .of_kind(kind)
                .filter(|found| found.metadata.namespace.as_deref() == Some(namespace))
                .filter(|found| {
                    wanted.into_iter().flatten().all(|(key, value)| {
                        let labels = found.metadata.labels.as_ref();
                        labels
                            .and_then(|labels| labels.get(key))
                            .map(String::as_str)
                            == value.as_str()
                    })
                })
                .map(|found| Key::of(found).title()),
        );
        if !catalogue.covers(kind) {
            names.push(format!(
                "other {kind} objects in {namespace} that were not read"
            ));
        }
    }
    listed(names)
}

fn listed(mut names: Vec<String>) -> String {
    names.sort();
    names.dedup();
    let more = names.len().saturating_sub(MAX_NAMED);
    names.truncate(MAX_NAMED);
    if names.is_empty() {
        return "None".into();
    }
    let text = joined(names);
    if more > 0 {
        format!("{text} and {more} more")
    } else {
        text
    }
}
