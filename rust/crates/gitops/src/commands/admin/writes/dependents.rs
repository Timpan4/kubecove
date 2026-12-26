//! What uses a repository, destination or project, for the notices of a review.
use super::super::lists;
use crate::models::{AppError, GitOpsReadOutcome};
use kube::Client;
use kube::api::DynamicObject;
use serde_json::Value;
use std::collections::BTreeMap;

const GROUP: &str = "argoproj.io";
/// A longer list would hide the rest of the review.
const MAX_NAMED: usize = 100;

pub(super) enum Used<'a> {
    Repository {
        url: &'a str,
        /// A credential template serves every address that starts with its own.
        prefix: bool,
    },
    Destination {
        name: Option<&'a str>,
        server: Option<&'a str>,
        /// Cluster generators select destinations by the labels of their Secret.
        labels: Option<&'a BTreeMap<String, String>>,
    },
    Project(&'a str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Use {
    No,
    /// The value comes from a generator or a patch, so only Argo CD knows it.
    Unclear,
    Yes,
}

#[derive(Default)]
pub(super) struct Dependents {
    named: Vec<String>,
    unclear: Vec<String>,
    /// `ApplicationSet`s that generate Applications for the destination, and whether that is sure.
    generating: Vec<(String, Use)>,
    /// What could not be read, such as `list applications.argoproj.io in all namespaces denied`.
    hidden: Option<String>,
}

impl Dependents {
    /// Whether every object was read and none uses it.
    pub(super) fn none(&self) -> bool {
        self.named.is_empty() && self.unclear.is_empty() && self.hidden.is_none()
    }

    pub(super) fn notices(&self) -> Vec<String> {
        let mut notices: Vec<String> = self
            .named
            .iter()
            .take(MAX_NAMED)
            .map(|name| format!("Used by {name}."))
            .collect();
        if self.named.len() > MAX_NAMED {
            notices.push(format!("Used by {} more.", self.named.len() - MAX_NAMED));
        }
        notices.extend(self.unclear.iter().take(MAX_NAMED).map(|name| {
            format!("{name} may use it. It fills in the value itself, so KubeCove cannot tell.")
        }));
        if self.unclear.len() > MAX_NAMED {
            notices.push(format!(
                "{} more objects may use it.",
                self.unclear.len() - MAX_NAMED
            ));
        }
        match &self.hidden {
            Some(hidden) if notices.is_empty() => notices.push(format!(
                "It is not known whether an Application or ApplicationSet uses it: {hidden}."
            )),
            Some(hidden) => notices.push(format!(
                "More objects may use it that you cannot see here: {hidden}."
            )),
            None if notices.is_empty() => {
                notices.push("No Application or ApplicationSet uses it.".into());
            }
            None => {}
        }
        notices
    }

    /// Whether removing the destination can also remove what was deployed there: an
    /// `ApplicationSet` deletes an Application that it no longer generates.
    pub(super) fn can_delete(&self) -> bool {
        !self.generating.is_empty() || self.hidden.is_some()
    }

    /// For a destination that is about to be registered.
    pub(super) fn arrival(&self) -> Vec<String> {
        let mut notices = self.generated(|name, sure| {
            let verb = if sure { "can" } else { "may" };
            format!(
                "{name} {verb} generate Applications for this cluster and deploy to it. KubeCove cannot preview them."
            )
        });
        let generates = |name: &String| self.generating.iter().any(|(known, _)| known == name);
        let named: Vec<_> = self.named.iter().filter(|name| !generates(name)).collect();
        notices.extend(named.iter().take(MAX_NAMED).map(|name| {
            format!("{name} already names this cluster, so Argo CD can deploy it there.")
        }));
        if named.len() > MAX_NAMED {
            notices.push(format!(
                "{} more objects already name this cluster.",
                named.len() - MAX_NAMED
            ));
        }
        let unclear = self.unclear.iter().filter(|name| !generates(name));
        notices.extend(unclear.take(MAX_NAMED).map(|name| {
            format!("{name} may deploy to this cluster. It fills in the value itself, so KubeCove cannot tell.")
        }));
        notices.extend(self.hidden.as_ref().map(|hidden| {
            format!(
                "More Applications may be deployed to this cluster than KubeCove can see: {hidden}."
            )
        }));
        notices
    }

    /// For a destination that is about to be removed, beside [`Self::notices`].
    pub(super) fn departure(&self) -> Vec<String> {
        let mut notices = self.generated(|name, sure| {
            let verb = if sure { "stops" } else { "may stop" };
            format!(
                "{name} {verb} generating Applications for this cluster. It can delete them and what they deployed. KubeCove cannot preview that."
            )
        });
        if self.generating.is_empty() && self.hidden.is_some() {
            notices.push(
                "If an ApplicationSet that KubeCove cannot see generated Applications for this cluster, it can delete them and what they deployed.".into(),
            );
        }
        notices
    }

    fn generated(&self, text: impl Fn(&str, bool) -> String) -> Vec<String> {
        let mut notices: Vec<_> = self
            .generating
            .iter()
            .take(MAX_NAMED)
            .map(|(name, sure)| text(name, *sure == Use::Yes))
            .collect();
        if self.generating.len() > MAX_NAMED {
            notices.push(format!(
                "{} more ApplicationSets generate Applications for clusters.",
                self.generating.len() - MAX_NAMED
            ));
        }
        notices
    }
}

pub(super) async fn find(
    client: &Client,
    namespace: &str,
    used: &Used<'_>,
) -> Result<Dependents, AppError> {
    let kinds = [(GROUP, "Application"), (GROUP, "ApplicationSet")];
    let (listed, mut gaps) = lists::list(client, &kinds, &[namespace.to_owned()]).await?;
    let mut found = Dependents::default();
    let mut applications = false;
    for list in listed {
        applications |= list.kind == "Application";
        for object in &list.objects {
            if of_another_instance(object, namespace) {
                continue;
            }
            let name = format!(
                "{} {}/{}",
                list.kind,
                object.metadata.namespace.as_deref().unwrap_or_default(),
                object.metadata.name.as_deref().unwrap_or_default()
            );
            let spec = &object.data["spec"];
            let usage = if list.kind == "Application" {
                application(spec, used)
            } else {
                if let Used::Destination { labels, .. } = used {
                    let generating = cluster_generators(&spec["generators"], *labels);
                    if generating != Use::No {
                        found.generating.push((name.clone(), generating));
                    }
                }
                application_set(spec, used)
            };
            match usage {
                Use::Yes => found.named.push(name),
                Use::Unclear => found.unclear.push(name),
                Use::No => {}
            }
        }
        gaps.extend(list.gaps);
    }
    found.named.sort_unstable();
    found.unclear.sort_unstable();
    found.generating.sort_unstable();
    found.hidden = if gaps.is_empty() {
        (!applications).then(|| "Kubernetes does not serve Applications here".into())
    } else {
        let gaps: Vec<_> = gaps
            .iter()
            .map(|gap| {
                let outcome = match gap.outcome {
                    GitOpsReadOutcome::Denied => "denied",
                    GitOpsReadOutcome::Failed => "failed",
                };
                let place = gap.namespace.as_deref().unwrap_or("all namespaces");
                format!("{} in {place} {outcome}", gap.permission)
            })
            .collect();
        Some(gaps.join(", "))
    };
    Ok(found)
}

/// Argo CD names the instance that works on an Application since 2.11.
fn of_another_instance(object: &DynamicObject, namespace: &str) -> bool {
    object
        .data
        .pointer("/status/controllerNamespace")
        .and_then(Value::as_str)
        .is_some_and(|controller| !controller.is_empty() && controller != namespace)
}

fn application(spec: &Value, used: &Used<'_>) -> Use {
    match used {
        Used::Repository { .. } => spec["sources"]
            .as_array()
            .into_iter()
            .flatten()
            .chain([
                &spec["source"],
                // Argo CD reads and writes the repository of the dry source.
                &spec["sourceHydrator"]["drySource"],
                &spec["sourceHydrator"]["syncSource"],
            ])
            .map(|source| repository(source, used))
            .max()
            .unwrap_or(Use::No),
        Used::Destination { name, server, .. } => {
            let destination = &spec["destination"];
            let same = |value: &Value, wanted: Option<&str>| {
                compare(value, |value| {
                    wanted.is_some_and(|wanted| address(value) == address(wanted))
                })
            };
            same(&destination["server"], *server).max(same(&destination["name"], *name))
        }
        Used::Project(project) => match spec["project"].as_str() {
            None | Some("") if *project == "default" => Use::Yes,
            _ => compare(&spec["project"], |value| value == *project),
        },
    }
}

fn application_set(spec: &Value, used: &Used<'_>) -> Use {
    let patched = if spec["templatePatch"].is_string() {
        Use::Unclear
    } else {
        Use::No
    };
    patched
        .max(application(&spec["template"]["spec"], used))
        .max(generators(&spec["generators"], used))
}

/// Matrix and merge generators hold other generators.
fn generators(value: &Value, used: &Used<'_>) -> Use {
    let found = match value {
        Value::Array(items) => items.iter().map(|item| generators(item, used)).max(),
        Value::Object(fields) => fields
            .iter()
            .map(|(key, value)| match (key.as_str(), used) {
                // Free data of the user, not generators.
                ("elements" | "values" | "selector", _) => Use::No,
                // An override without a project keeps the one of the ApplicationSet.
                ("template", Used::Project(_))
                    if value["spec"]["project"].as_str().is_none_or(str::is_empty) =>
                {
                    Use::No
                }
                ("template", _) => application(&value["spec"], used),
                ("git", Used::Repository { .. }) => {
                    repository(value, used).max(generators(value, used))
                }
                ("clusters", Used::Destination { labels, .. }) => {
                    selected(&value["selector"], *labels).max(generators(value, used))
                }
                ("clusterDecisionResource", Used::Destination { .. }) => Use::Unclear,
                _ => generators(value, used),
            })
            .max(),
        _ => None,
    };
    found.unwrap_or(Use::No)
}

/// What the cluster generators of an `ApplicationSet` do with a destination that has `labels`.
fn cluster_generators(generators: &Value, labels: Option<&BTreeMap<String, String>>) -> Use {
    generators
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|generator| {
            let clusters = if generator["clusters"].is_object() {
                selected(&generator["clusters"]["selector"], labels)
            } else {
                Use::No
            };
            let decided = if generator["clusterDecisionResource"].is_object() {
                Use::Unclear
            } else {
                Use::No
            };
            let nested = |kind: &str| cluster_generators(&generator[kind]["generators"], labels);
            [clusters, decided, nested("matrix"), nested("merge")]
        })
        .max()
        .unwrap_or(Use::No)
}

fn selected(selector: &Value, labels: Option<&BTreeMap<String, String>>) -> Use {
    let matches = selector["matchLabels"]
        .as_object()
        .into_iter()
        .flatten()
        .all(|(key, value)| {
            labels
                .and_then(|labels| labels.get(key))
                .map(String::as_str)
                == value.as_str()
        });
    let expressions = selector["matchExpressions"]
        .as_array()
        .is_some_and(|expressions| !expressions.is_empty());
    match (matches, expressions) {
        (false, _) => Use::No,
        (true, true) => Use::Unclear,
        (true, false) => Use::Yes,
    }
}

fn repository(source: &Value, used: &Used<'_>) -> Use {
    let Used::Repository { url, prefix } = used else {
        return Use::No;
    };
    compare(&source["repoURL"], |value| {
        address(value) == address(url) || *prefix && template_length(url, value).is_some()
    })
}

/// How much of `url` a credential template covers. Argo CD takes the one that covers most.
pub(super) fn template_length(template: &str, url: &str) -> Option<usize> {
    let template = normalized(template);
    (!template.is_empty() && normalized(url).starts_with(&template)).then_some(template.len())
}

fn compare(value: &Value, same: impl Fn(&str) -> bool) -> Use {
    match value.as_str() {
        Some(value) if value.contains("{{") => Use::Unclear,
        Some(value) if !value.is_empty() && same(value) => Use::Yes,
        _ => Use::No,
    }
}

/// Equal for every form of one address. Argo CD tells an address with a final `/` from one without,
/// but both reach the same server.
pub(super) fn address(url: &str) -> String {
    normalized(url.trim().trim_end_matches('/'))
}

/// `git.NormalizeGitURL` of Argo CD: `git@host:path` and `ssh://git@host/path.git` are one
/// repository.
fn normalized(url: &str) -> String {
    let url = url.trim().to_lowercase();
    let short = url
        .split_once('@')
        .is_some_and(|(user, host)| !user.contains(['/', ':']) && !host.contains('@'));
    let url = match url.strip_prefix("ssh://") {
        Some(rest) => rest.to_owned(),
        None if short => url.replacen(':', "/", 1),
        None => url,
    };
    url.strip_suffix(".git").unwrap_or(&url).to_owned()
}
