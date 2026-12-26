//! The identity each Kustomization, `HelmRelease` and `ResourceSet` applies with. What a service
//! account may do is never checked, so nothing here calls a tenant isolated.
use super::super::lists;
use super::controllers::{Controllers, DefaultAccount};
use super::objects::{HELM, KUSTOMIZE, OPERATOR, Objects};
use crate::commands::delivery::flux::object::FluxObject;
use crate::commands::helpers::validate_path_segment;
use crate::commands::json::at;
use crate::models::{
    AppError, FluxImpersonation, FluxTenantBoundary, FluxTenantIdentity, GitOpsReadGap,
    GitOpsReadOutcome,
};
use k8s_openapi::api::core::v1::ServiceAccount;
use kube::Client;
use kube::api::Api;
use kubecove_kube::commands::list_projection::bounded_join_all;
use std::collections::{BTreeMap, BTreeSet};

/// Its Deployment is not read, and it can have a default service account of its own.
const FLUX_OPERATOR: &str = "flux-operator";

/// The kinds that apply objects, with the controller that applies them.
const APPLIERS: [(&str, &str, &str); 3] = [
    (KUSTOMIZE, "Kustomization", "kustomize-controller"),
    (HELM, "HelmRelease", "helm-controller"),
    (OPERATOR, "ResourceSet", FLUX_OPERATOR),
];

/// Service accounts looked up in one read.
const MAX_ACCOUNTS: usize = 100;
const CONCURRENT_LOOKUPS: usize = 4;

/// The service account `object` applies with, and whether it is the controller's default.
fn account(
    object: &FluxObject<'_>,
    component: &str,
    controllers: &Controllers,
) -> Option<(DefaultAccount, bool)> {
    if let Some(own) = object.text("/spec/serviceAccountName") {
        return Some((DefaultAccount::Named(own.to_owned()), false));
    }
    Some((controllers.default_account(component)?, true))
}

/// Whether `object` applies to another cluster.
fn remote(object: &FluxObject<'_>) -> bool {
    at(&object.data, "/spec/kubeConfig").is_some_and(|config| !config.is_null())
}

fn appliers(objects: &Objects) -> impl Iterator<Item = (&str, &'static str, &FluxObject<'static>)> {
    APPLIERS.into_iter().flat_map(move |(_, kind, component)| {
        objects.of(kind).iter().filter_map(move |object| {
            Some((object.reference.namespace.as_deref()?, component, object))
        })
    })
}

#[derive(Default)]
struct Tenant {
    objects: usize,
    accounts: BTreeSet<String>,
    as_controller: usize,
    unknown: usize,
    /// Each `ResourceSet` that names no service account.
    by_operator: usize,
    remote: usize,
}

/// Every namespace that applies something. Any doubt leaves it not known, with the doubt named.
pub(super) fn tenants(objects: &Objects, controllers: &Controllers) -> Vec<FluxTenantBoundary> {
    let mut tenants: BTreeMap<&str, Tenant> = BTreeMap::new();
    for (namespace, component, object) in appliers(objects) {
        let tenant = tenants.entry(namespace).or_default();
        tenant.objects += 1;
        if remote(object) {
            tenant.remote += 1;
            continue;
        }
        match account(object, component, controllers) {
            None if component == FLUX_OPERATOR => tenant.by_operator += 1,
            None => tenant.unknown += 1,
            Some((DefaultAccount::Named(name), _)) if !controllers.runs_as(namespace, &name) => {
                tenant.accounts.insert(name);
            }
            Some(_) => tenant.as_controller += 1,
        }
    }
    tenants
        .into_iter()
        .map(|(namespace, tenant)| {
            let unread: Vec<&str> = APPLIERS
                .into_iter()
                .filter(|(group, kind, _)| !objects.covers(group, kind, namespace))
                .map(|(_, kind, _)| kind)
                .collect();
            let (identity, detail) = tenant.verdict(namespace, &unread);
            FluxTenantBoundary {
                namespace: namespace.to_owned(),
                objects: tenant.objects,
                identity,
                detail,
            }
        })
        .collect()
}

impl Tenant {
    fn verdict(&self, namespace: &str, unread: &[&str]) -> (FluxTenantIdentity, String) {
        let count = |number: usize| match number {
            1 => "1 object applies".to_owned(),
            _ => format!("{number} objects apply"),
        };
        if self.as_controller > 0 {
            let detail = format!(
                "{} with the permissions of the controller.",
                count(self.as_controller)
            );
            return (FluxTenantIdentity::Controller, detail);
        }
        if !unread.is_empty() {
            let detail = format!(
                "Not known, because not every {} here could be read.",
                unread.join(" and ")
            );
            return (FluxTenantIdentity::NotKnown, detail);
        }
        if self.unknown > 0 {
            let detail = format!(
                "Not known, because {} with a default service account that could not be read.",
                count(self.unknown)
            );
            return (FluxTenantIdentity::NotKnown, detail);
        }
        if self.by_operator > 0 {
            let detail = match self.by_operator {
                1 => "Not known, because 1 ResourceSet names no service account. It applies with the permissions or the default account of Flux Operator.".to_owned(),
                several => format!(
                    "Not known, because {several} ResourceSets name no service account. They apply with the permissions or the default account of Flux Operator."
                ),
            };
            return (FluxTenantIdentity::NotKnown, detail);
        }
        if self.remote > 0 {
            let detail = format!(
                "Not known, because {} to another cluster with a kubeconfig.",
                count(self.remote)
            );
            return (FluxTenantIdentity::NotKnown, detail);
        }
        let accounts: Vec<&str> = self.accounts.iter().map(String::as_str).collect();
        let detail = match accounts.as_slice() {
            [account] => format!(
                "{} as service account {account} in namespace {namespace}. Its permissions were not checked.",
                count(self.objects)
            ),
            accounts => format!(
                "{} as service accounts {} in namespace {namespace}. Their permissions were not checked.",
                count(self.objects),
                accounts.join(", ")
            ),
        };
        (FluxTenantIdentity::OwnAccounts, detail)
    }
}

pub(super) struct Accounts {
    pub(super) rows: Vec<FluxImpersonation>,
    pub(super) gaps: Vec<GitOpsReadGap>,
}

/// The service accounts that objects apply with, and whether each exists.
pub(super) async fn impersonation(
    client: &Client,
    objects: &Objects,
    controllers: &Controllers,
) -> Result<Accounts, AppError> {
    let mut rows: BTreeMap<(String, String), FluxImpersonation> = BTreeMap::new();
    let mut here = BTreeSet::new();
    for (namespace, component, object) in appliers(objects) {
        let Some((DefaultAccount::Named(name), defaulted)) =
            account(object, component, controllers)
        else {
            continue;
        };
        let key = (namespace.to_owned(), name.clone());
        if !remote(object) {
            here.insert(key.clone());
        }
        let row = rows.entry(key).or_insert_with(|| FluxImpersonation {
            namespace: namespace.to_owned(),
            service_account: name,
            exists: None,
            defaulted: true,
            objects: Vec::new(),
        });
        // One object that names it is enough for the account to be a choice of the tenant.
        row.defaulted &= defaulted;
        row.objects.push(object.reference.clone());
    }
    let mut gaps = Vec::new();
    if here.len() > MAX_ACCOUNTS {
        gaps.push(GitOpsReadGap {
            permission: format!("get serviceaccounts after the first {MAX_ACCOUNTS}"),
            namespace: None,
            outcome: GitOpsReadOutcome::Failed,
        });
    }
    let checked: Vec<_> = here.into_iter().take(MAX_ACCOUNTS).collect();
    // Collected first: a lazy iterator held across the await would keep the read from being `Send`.
    let reads: Vec<_> = checked
        .iter()
        .map(|(namespace, name)| exists(client, namespace, name))
        .collect();
    let answers = bounded_join_all(reads, CONCURRENT_LOOKUPS).await;
    for (key, answer) in checked.into_iter().zip(answers) {
        match answer {
            Ok(found) => {
                if let Some(row) = rows.get_mut(&key) {
                    row.exists = Some(found);
                }
            }
            Err(error) => {
                let gap = GitOpsReadGap {
                    permission: "get serviceaccounts".to_owned(),
                    namespace: Some(key.0),
                    outcome: lists::outcome(error)?,
                };
                if !gaps.contains(&gap) {
                    gaps.push(gap);
                }
            }
        }
    }
    Ok(Accounts {
        rows: rows.into_values().collect(),
        gaps,
    })
}

/// Metadata only, because nothing else of the account is needed.
async fn exists(client: &Client, namespace: &str, name: &str) -> Result<bool, AppError> {
    validate_path_segment(name, "service account")?;
    let api: Api<ServiceAccount> = Api::namespaced(client.clone(), namespace);
    Ok(api.get_metadata_opt(name).await?.is_some())
}
