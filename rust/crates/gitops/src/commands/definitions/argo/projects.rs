//! The `AppProject` that an Application names, with the projects of the draft in place of the live
//! ones.
use super::super::live::{Reader, unread};
use super::super::{Subject, error_at, warning};
use super::GROUP;
use super::project::{self, Verdict, serves};
use crate::commands::delivery::argo::report::text;
use crate::models::{AppError, DefinitionIssue, PlanObjectRef};
use kubecove_kube::commands::helpers::resource_json_value;
use serde_json::Value;

pub(super) struct Projects {
    items: Vec<Value>,
    /// A project that is not in `items` can still exist.
    incomplete: bool,
}

pub(super) enum Found<'a> {
    One(&'a Value),
    Missing,
    /// Why the project is not known.
    Unknown(String),
}

impl Projects {
    pub(super) async fn load(reader: &Reader, subjects: &[Subject]) -> Result<Self, AppError> {
        let mut incomplete = false;
        let mut live = match reader.list(GROUP, "AppProject", None).await {
            Ok(items) => items,
            Err(error) => {
                unread(error, "AppProjects", None)?;
                incomplete = true;
                Vec::new()
            }
        };
        if incomplete {
            let mut namespaces: Vec<_> = subjects
                .iter()
                .filter_map(|subject| subject.draft.reference.namespace.as_deref())
                .collect();
            namespaces.sort_unstable();
            namespaces.dedup();
            for namespace in namespaces {
                match reader.list(GROUP, "AppProject", Some(namespace)).await {
                    Ok(items) => live.extend(items),
                    Err(error) => {
                        unread(error, "AppProjects", None)?;
                    }
                }
            }
        }
        for subject in subjects {
            if subject.draft.reference.kind == "AppProject" {
                let draft = &subject.draft.object;
                live.retain(|known| {
                    known.metadata.name != draft.metadata.name
                        || known.metadata.namespace != draft.metadata.namespace
                });
                live.push(draft.clone());
            }
        }
        Ok(Self {
            items: live
                .iter()
                .map(resource_json_value)
                .collect::<Result<_, _>>()?,
            incomplete,
        })
    }

    /// Argo CD reads projects from its own namespace, which an Application elsewhere does not name.
    pub(super) fn find(&self, name: &str, namespace: &str) -> Found<'_> {
        let named: Vec<&Value> = self
            .items
            .iter()
            .filter(|project| text(project, "/metadata/name") == Some(name))
            .collect();
        if let Some(own) = named
            .iter()
            .copied()
            .find(|project| text(project, "/metadata/namespace") == Some(namespace))
        {
            return Found::One(own);
        }
        match named[..] {
            [only] => Found::One(only),
            [] if self.incomplete => Found::Unknown(format!(
                "AppProject {name} could not be read, so its rules were not checked."
            )),
            [] => Found::Missing,
            _ => {
                let serving: Vec<&Value> = named
                    .iter()
                    .copied()
                    .filter(|project| serves(project, namespace))
                    .collect();
                match serving[..] {
                    [only] => Found::One(only),
                    _ => Found::Unknown(format!(
                        "Several namespaces have an AppProject {name}, so its rules were not checked."
                    )),
                }
            }
        }
    }

    /// What the project rules say about an Application, as an issue on `object`.
    pub(super) fn check(
        &self,
        object: &PlanObjectRef,
        spec: &Value,
        namespace: &str,
    ) -> Option<DefinitionIssue> {
        let name = text(spec, "/project").unwrap_or("default");
        let field = "spec.project";
        match self.find(name, namespace) {
            Found::Missing => Some(error_at(
                object,
                field,
                format!("AppProject {name} does not exist."),
            )),
            Found::Unknown(why) => Some(warning(object, field, why)),
            Found::One(found) => match project::permits(found, spec, namespace) {
                Verdict::Allowed => None,
                Verdict::Denied(why) => Some(error_at(object, field, why)),
                Verdict::Unknown(why) => Some(warning(object, field, why)),
            },
        }
    }
}
