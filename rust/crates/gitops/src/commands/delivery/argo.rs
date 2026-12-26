//! Argo CD adapter of the delivery trace, from the Application, its `AppProject` and its parent
//! Applications and `ApplicationSets` alone.
//!
//! An Application reports revisions, not images. The image a pending revision asks for is not in
//! the Kubernetes API, so nothing here names it.
mod blockers;
mod cron;
pub(in crate::commands) mod glob;
mod lineage;
mod list_facts;
pub(in crate::commands) mod report;
pub(in crate::commands) mod source;
mod sync_windows;

#[cfg(test)]
mod lineage_tests;
#[cfg(test)]
mod tests;

use super::{ControllerQuery, ControllerRead, identity, read_gap};
use crate::commands::gitops_crd::{
    discover_api_resources, find_discovered_api_resource, get_crd_object,
};
use crate::models::{
    AppError, AppErrorKind, DeliveryClaimConfirmation, DeliveryController,
    DeliveryDestinationState, DeliveryGap, DeliveryGapReason, DeliveryIdentity, DeliveryLineage,
    DeliveryListFacts, DeliveryObjectRef, DeliveryProvider,
};
use blockers::Project;
use chrono::{DateTime, Utc};
use kube::Client;
use kube::api::{Api, ApiResource, DynamicObject};
use kubecove_kube::commands::helpers::{list_params, validate_api_resource, validate_path_segment};
use report::Report;

/// What an Application in a list says about its delivery, and the object it is about.
pub(super) fn list_facts(
    cluster: &str,
    app: &DynamicObject,
) -> (DeliveryListFacts, DeliveryObjectRef) {
    list_facts::facts(cluster, app, Utc::now())
}

pub(in crate::commands) const GROUP: &str = "argoproj.io";
/// Applications are listed by name, one per namespace that has it.
const MAX_NAMESAKES: u32 = 20;
const ELSEWHERE: &str = "It may live in another management cluster.";

pub(super) async fn read(
    query: &ControllerQuery<'_>,
) -> Result<Result<ControllerRead, DeliveryGap>, AppError> {
    let requested = requested(query);
    let resources = match discover_api_resources(query.client, &[GROUP]).await {
        Ok(resources) => resources,
        Err(error) => return Ok(Err(read_gap(error, requested)?)),
    };
    let app = match find_application(query, &resources, requested).await? {
        Ok(app) => app,
        Err(gap) => return Ok(Err(gap)),
    };
    let report = Report::new(query.cluster, &app);
    let project = if blockers::needs_project(&report) {
        Some(read_project(query.client, &resources, &report).await?)
    } else {
        None
    };
    let mut read = assemble(&report, project.as_ref(), query.managed, Utc::now());
    // The caller drops the report of a replaced Application, so its parents are not worth reading.
    if identity(query.uid, report.object.uid.as_deref()) != DeliveryIdentity::Replaced {
        lineage::attach(query.client, &resources, &app, &mut read.controller).await?;
    }
    Ok(Ok(read))
}

fn assemble(
    report: &Report<'_>,
    project: Option<&Project>,
    managed: Option<&DeliveryObjectRef>,
    now: DateTime<Utc>,
) -> ControllerRead {
    let mut conclusion = blockers::conclude(report, project, now);
    let destination = report.destination();
    if destination.state == DeliveryDestinationState::Unverified {
        conclusion.gaps.push(DeliveryGap {
            reason: DeliveryGapReason::NotReported,
            message: format!(
                "The Application deploys to {}, which no verified context maps to. Objects with the same name here are not its workloads.",
                destination.label
            ),
            object: Some(report.object.clone()),
        });
    }
    if destination.state == DeliveryDestinationState::SameCluster && report.compared_to_older_spec()
    {
        conclusion.gaps.push(DeliveryGap {
            reason: DeliveryGapReason::Unavailable,
            message: "Argo CD's list of managed resources is for an earlier version of this Application's spec, so the workloads in it were not read.".into(),
            object: Some(report.object.clone()),
        });
    }
    conclusion.gaps.extend(report.unattributed_duplicates());
    ControllerRead {
        confirmation: managed.map_or(DeliveryClaimConfirmation::Unknown, |managed| {
            report.confirms(managed)
        }),
        controller: DeliveryController {
            provider: DeliveryProvider::Argo,
            object: report.object.clone(),
            state: conclusion.state,
            statuses: report.statuses(),
            destination,
            sources: report.sources(),
            revisions: report.revisions(),
            blockers: conclusion.blockers,
            managed_by: report.managed_by(),
            managed_workloads: report.managed_workloads(),
            gaps: conclusion.gaps,
            lineage: Some(DeliveryLineage {
                parents: Vec::new(),
                source_roles: report.source_roles(),
            }),
        },
    }
}

/// The Application the query names. A tracking ID names one outside the control-plane namespace
/// as `<namespace>_<name>`, and no Kubernetes name contains an underscore.
fn requested(query: &ControllerQuery<'_>) -> DeliveryObjectRef {
    let (namespace, name) = match (query.namespace, query.name.split_once('_')) {
        (Some(namespace), _) => (Some(namespace), query.name),
        (None, Some((namespace, name))) => (Some(namespace), name),
        (None, None) => (None, query.name),
    };
    DeliveryObjectRef {
        cluster: query.cluster.to_string(),
        api_version: None,
        kind: query.kind.to_string(),
        namespace: namespace.map(str::to_string),
        name: name.to_string(),
        uid: None,
    }
}

pub(in crate::commands) async fn find_application(
    query: &ControllerQuery<'_>,
    resources: &[ApiResource],
    requested: DeliveryObjectRef,
) -> Result<Result<DynamicObject, DeliveryGap>, AppError> {
    let gap = |reason, message| DeliveryGap {
        reason,
        message,
        object: Some(requested.clone()),
    };
    let name = &requested.name;
    let Some(resource) = find_discovered_api_resource(resources, GROUP, "Application") else {
        return Ok(Err(gap(
            DeliveryGapReason::Missing,
            format!(
                "Argo CD Applications are not served here, so {name} was not read. {ELSEWHERE}"
            ),
        )));
    };
    if let Some(namespace) = requested.namespace.as_deref() {
        let read = get_crd_object(query.client.clone(), &resource, name, Some(namespace)).await;
        return match read {
            Ok(app) => Ok(Ok(app)),
            Err(error) => {
                let mut gap = read_gap(error, requested.clone())?;
                // Only a claim can point at another cluster. A person opened this one here.
                if gap.reason == DeliveryGapReason::Missing && query.managed.is_some() {
                    gap.message = format!("{} {ELSEWHERE}", gap.message);
                }
                Ok(Err(gap))
            }
        };
    }
    let list = match list_named(query.client, &resource, name).await {
        Ok(list) => list,
        Err(error) => {
            let mut gap = read_gap(error, requested.clone())?;
            gap.message = format!(
                "The claim names Application {name} without a namespace, and Applications in all namespaces could not be listed. {}",
                gap.message
            );
            return Ok(Err(gap));
        }
    };
    let truncated = list
        .metadata
        .continue_
        .is_some_and(|token| !token.is_empty());
    let mut named: Vec<DynamicObject> = list
        .items
        .into_iter()
        .filter(|app| app.metadata.name.as_deref() == Some(name))
        .collect();
    if truncated {
        return Ok(Err(gap(
            DeliveryGapReason::Truncated,
            format!(
                "Not every Application was listed, so which one is named {name} is unverified."
            ),
        )));
    }
    if named.len() > 1 {
        let mut namespaces: Vec<_> = named
            .iter()
            .filter_map(|app| app.metadata.namespace.as_deref())
            .collect();
        namespaces.sort_unstable();
        return Ok(Err(gap(
            DeliveryGapReason::NotReported,
            format!(
                "Applications named {name} exist in several namespaces ({}), and the claim does not say which one it means.",
                namespaces.join(", ")
            ),
        )));
    }
    Ok(named.pop().ok_or_else(|| {
        gap(
            DeliveryGapReason::Missing,
            format!("No Application named {name} exists in this context. {ELSEWHERE}"),
        )
    }))
}

async fn list_named(
    client: &Client,
    resource: &ApiResource,
    name: &str,
) -> Result<kube::core::ObjectList<DynamicObject>, AppError> {
    validate_path_segment(name, "resource name")?;
    validate_api_resource(resource)?;
    Api::<DynamicObject>::all_with(client.clone(), resource)
        .list(
            &list_params()
                .fields(&format!("metadata.name={name}"))
                .limit(MAX_NAMESAKES),
        )
        .await
        .map_err(AppError::from)
}

/// The project is always in the control-plane namespace, which the controller reports. An
/// Application without that report is taken to be in the control-plane namespace itself.
async fn read_project(
    client: &Client,
    resources: &[ApiResource],
    report: &Report<'_>,
) -> Result<Project, AppError> {
    let namespace = report
        .text("/status/controllerNamespace")
        .or(report.object.namespace.as_deref());
    let mut object = DeliveryObjectRef {
        cluster: report.object.cluster.clone(),
        api_version: report.object.api_version.clone(),
        kind: "AppProject".into(),
        namespace: namespace.map(str::to_string),
        name: report.text("/spec/project").unwrap_or("default").into(),
        uid: None,
    };
    let read = match find_discovered_api_resource(resources, GROUP, "AppProject") {
        Some(resource) => get_crd_object(client.clone(), &resource, &object.name, namespace).await,
        None => Err(AppError::new(
            "AppProject CRD not found",
            AppErrorKind::NotFound,
        )),
    };
    let read = match read {
        Ok(project) => {
            object.uid.clone_from(&project.metadata.uid);
            Ok(project)
        }
        Err(error) => Err(read_gap(error, object.clone())?),
    };
    Ok(Project { object, read })
}
