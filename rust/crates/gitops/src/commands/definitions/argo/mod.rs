//! What a change or retirement of Argo CD definitions reaches, read from the cluster. Argo CD
//! renders the content of an Application, so this never claims what a sync would deliver.
mod app_project;
mod application;
mod application_set;
mod generate;
mod project;
mod projects;
mod retire;

pub(super) use retire::retire;

use super::live::{Reader, unread};
use super::{Reach, Server, Subject};
use crate::commands::delivery::argo::report::{items, text};
use crate::models::{AppError, PlanObjectRef};
use generate::RESOURCES_FINALIZER;
use kube::api::DynamicObject;
use projects::Projects;
use serde_json::Value;

const GROUP: &str = "argoproj.io";
/// Entries of one list in a preview. The rest is counted.
const MAX_LISTED: usize = 500;

/// Consumers, children, inputs and steps of the drafts, without the definitions themselves.
pub(super) async fn change(
    reader: &Reader,
    server: Option<&Server>,
    subjects: &[Subject],
) -> Result<Reach, AppError> {
    let mut reach = Reach::default();
    let projects = Projects::load(reader, subjects).await?;
    for subject in subjects {
        match subject.draft.reference.kind.as_str() {
            "Application" => application::change(reader, subject, &projects, &mut reach).await?,
            "ApplicationSet" => {
                application_set::change(reader, server, subject, &projects, &mut reach).await?;
            }
            _ => app_project::change(reader, subject, &mut reach).await?,
        }
    }
    Ok(reach)
}

fn spec(object: &DynamicObject) -> &Value {
    object.data.get("spec").unwrap_or(&Value::Null)
}

/// Applications in every namespace, or in one when the user may only read that.
struct Applications {
    items: Vec<DynamicObject>,
    /// Applications in other namespaces may be missing.
    incomplete: bool,
}

async fn applications(
    reader: &Reader,
    namespace: Option<&str>,
    what: &str,
    object: &PlanObjectRef,
    reach: &mut Reach,
) -> Result<Applications, AppError> {
    let error = match reader.list(GROUP, "Application", None).await {
        Ok(items) => {
            return Ok(Applications {
                items,
                incomplete: false,
            });
        }
        Err(error) => error,
    };
    reach
        .partial
        .push(unread(error, what, Some(object.clone()))?);
    reach.incomplete = true;
    let items = match reader.list(GROUP, "Application", namespace).await {
        Ok(items) => items,
        Err(error) => {
            unread(error, what, None)?;
            Vec::new()
        }
    };
    Ok(Applications {
        items,
        incomplete: true,
    })
}

/// `resources-finalizer.argocd.argoproj.io`, or one with a propagation policy after a slash.
fn is_resources_finalizer(finalizer: &str) -> bool {
    finalizer
        .strip_prefix(RESOURCES_FINALIZER)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// Whether deleting this Application also deletes what it delivered.
fn deletes_resources(application: &DynamicObject) -> bool {
    application
        .metadata
        .finalizers
        .iter()
        .flatten()
        .any(|finalizer| is_resources_finalizer(finalizer))
}

/// The objects that Argo CD reports for an Application. `None` before its first comparison.
fn delivered(application: &DynamicObject) -> Option<Vec<PlanObjectRef>> {
    application.data.pointer("/status/resources")?;
    Some(
        items(&application.data, "/status/resources")
            .iter()
            .map(|entry| {
                let version = text(entry, "/version").unwrap_or("v1");
                PlanObjectRef {
                    api_version: match text(entry, "/group") {
                        Some(group) => format!("{group}/{version}"),
                        None => version.to_owned(),
                    },
                    kind: text(entry, "/kind").unwrap_or_default().to_owned(),
                    namespace: text(entry, "/namespace").map(str::to_owned),
                    name: text(entry, "/name").unwrap_or_default().to_owned(),
                }
            })
            .collect(),
    )
}
