//! The flags of the Flux controllers that set tenant boundaries.
use super::super::lists;
use crate::models::{
    AppError, FluxAdminController, GitOpsProviderHealth, GitOpsReadGap, GitOpsReadOutcome,
};
use k8s_openapi::api::apps::v1::Deployment;
use k8s_openapi::api::core::v1::Container;
use kube::Client;
use kube::api::{Api, ListParams};
use std::collections::BTreeMap;

/// Deployments read in one namespace. Flux installs seven, and a few more with sharding.
const MAX_DEPLOYMENTS: u32 = 100;

pub(super) const COMPONENTS: [&str; 7] = [
    "source-controller",
    "kustomize-controller",
    "helm-controller",
    "notification-controller",
    "image-reflector-controller",
    "image-automation-controller",
    "source-watcher",
];

/// What the arguments of one controller say. `None` where they do not say it clearly, such as a
/// value taken from an environment variable.
pub(super) struct Workload {
    pub(super) component: &'static str,
    namespace: String,
    name: String,
    pub(super) refs_blocked: Option<bool>,
    pub(super) remote_bases_blocked: Option<bool>,
    pub(super) default_account: Option<DefaultAccount>,
    /// The account the controller itself runs with.
    own_account: String,
    /// The Flux version its manifests belong to.
    pub(super) distribution: Option<String>,
    /// Namespace and name of the Kustomization that applied it.
    pub(super) applied_by: Option<(String, String)>,
    /// The Helm release that installed it.
    pub(super) helm_release: Option<String>,
}

pub(super) struct Controllers {
    pub(super) workloads: Vec<Workload>,
    pub(super) gaps: Vec<GitOpsReadGap>,
}

impl Controllers {
    pub(super) async fn read(client: &Client, namespaces: &[String]) -> Result<Self, AppError> {
        let mut found = Self {
            workloads: Vec::new(),
            gaps: Vec::new(),
        };
        let params = ListParams::default()
            .labels("app.kubernetes.io/part-of=flux")
            .limit(MAX_DEPLOYMENTS);
        for namespace in namespaces {
            let gap = |permission: String, outcome| GitOpsReadGap {
                permission,
                namespace: Some(namespace.clone()),
                outcome,
            };
            let api: Api<Deployment> = Api::namespaced(client.clone(), namespace);
            match api.list(&params).await.map_err(AppError::from) {
                Ok(list) => {
                    if list
                        .metadata
                        .continue_
                        .is_some_and(|token| !token.is_empty())
                    {
                        found.gaps.push(gap(
                            format!("list deployments.apps after the first {MAX_DEPLOYMENTS}"),
                            GitOpsReadOutcome::Failed,
                        ));
                    }
                    found
                        .workloads
                        .extend(list.items.iter().filter_map(Workload::read));
                }
                Err(error) => {
                    let outcome = lists::outcome(error)?;
                    found
                        .gaps
                        .push(gap("list deployments.apps".to_owned(), outcome));
                }
            }
        }
        Ok(found)
    }

    /// Whether `component` refuses references to other namespaces.
    pub(super) fn refs_blocked(&self, component: &str) -> Option<bool> {
        self.agreed(component, |workload| workload.refs_blocked)
    }

    /// The account `component` applies with when an object names none.
    pub(super) fn default_account(&self, component: &str) -> Option<DefaultAccount> {
        self.agreed(component, |workload| workload.default_account.clone())
    }

    /// Whether a controller runs with this account, which then has the controller's permissions.
    pub(super) fn runs_as(&self, namespace: &str, account: &str) -> bool {
        self.workloads
            .iter()
            .any(|workload| workload.namespace == namespace && workload.own_account == account)
    }

    /// Shards run the same component more than once. An unread or differing one leaves it unknown.
    fn agreed<T: PartialEq>(
        &self,
        component: &str,
        value: impl Fn(&Workload) -> Option<T>,
    ) -> Option<T> {
        if !self.gaps.is_empty() {
            return None;
        }
        agreed(
            self.workloads
                .iter()
                .filter(|workload| workload.component == component)
                .map(value),
        )
    }

    /// The controllers of the controller panel, with their flags.
    pub(super) fn describe(&self, health: &GitOpsProviderHealth) -> Vec<FluxAdminController> {
        health
            .instances
            .iter()
            .flat_map(|instance| &instance.controllers)
            .map(|controller| {
                let workload = self.workloads.iter().find(|workload| {
                    workload.namespace == controller.namespace && workload.name == controller.name
                });
                FluxAdminController {
                    component: controller.component.clone(),
                    namespace: controller.namespace.clone(),
                    version: controller.version.clone(),
                    cross_namespace_refs_blocked: workload
                        .and_then(|workload| workload.refs_blocked),
                    default_service_account: workload
                        .and_then(|workload| workload.default_account.clone())
                        .and_then(DefaultAccount::name),
                }
            })
            .collect()
    }
}

/// The account a controller applies with when an object names none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum DefaultAccount {
    /// The controller's own, because its flag is not set.
    Own,
    Named(String),
}

impl DefaultAccount {
    fn name(self) -> Option<String> {
        match self {
            Self::Own => None,
            Self::Named(name) => Some(name),
        }
    }
}

/// The value that all of `values` have. `None` without any, or when one is unknown or differs.
pub(super) fn agreed<T: PartialEq>(mut values: impl Iterator<Item = Option<T>>) -> Option<T> {
    let first = values.next()??;
    values
        .all(|value| value.as_ref() == Some(&first))
        .then_some(first)
}

impl Workload {
    fn read(deployment: &Deployment) -> Option<Self> {
        let metadata = &deployment.metadata;
        let empty = BTreeMap::new();
        let labels = metadata.labels.as_ref().unwrap_or(&empty);
        let label = |key: &str| labels.get(key).cloned();
        let component = ["app.kubernetes.io/component", "app.kubernetes.io/name"]
            .into_iter()
            .filter_map(|key| labels.get(key))
            .find_map(|value| COMPONENTS.into_iter().find(|known| known == value))?;
        let pod = deployment.spec.template.spec.as_ref()?;
        let arguments = controller(&pod.containers, component).map(|container| {
            container
                .command
                .iter()
                .chain(&container.args)
                .flatten()
                .map(String::as_str)
                .collect::<Vec<_>>()
        });
        let arguments = arguments.as_deref();
        let managed_by_helm = labels
            .get("app.kubernetes.io/managed-by")
            .map(String::as_str)
            == Some("Helm");
        let release = metadata
            .annotations
            .as_ref()
            .and_then(|annotations| annotations.get("meta.helm.sh/release-name"));
        Some(Self {
            component,
            namespace: metadata.namespace.clone()?,
            name: metadata.name.clone()?,
            refs_blocked: arguments.and_then(|all| switch(all, "no-cross-namespace-refs")),
            remote_bases_blocked: arguments.and_then(|all| switch(all, "no-remote-bases")),
            default_account: arguments.and_then(|all| value(all, "default-service-account")),
            own_account: pod
                .service_account_name
                .clone()
                .unwrap_or_else(|| "default".to_owned()),
            distribution: label("app.kubernetes.io/version"),
            applied_by: label("kustomize.toolkit.fluxcd.io/namespace")
                .zip(label("kustomize.toolkit.fluxcd.io/name")),
            helm_release: managed_by_helm.then(|| release.cloned().unwrap_or_default()),
        })
    }
}

/// The container that runs the controller, never an injected sidecar.
fn controller<'a>(containers: &'a [Container], component: &str) -> Option<&'a Container> {
    containers
        .iter()
        .find(|container| container.name == component || container.name == "manager")
        .or_else(|| containers.first().filter(|_| containers.len() == 1))
}

/// A boolean flag, `false` when it is not set. The last one counts, as in the controller.
fn switch(arguments: &[&str], name: &str) -> Option<bool> {
    let mut set = Some(false);
    for argument in arguments {
        let Some(rest) = named(argument, name) else {
            continue;
        };
        set = match rest {
            "" | "=1" | "=t" | "=T" | "=true" | "=TRUE" | "=True" => Some(true),
            "=0" | "=f" | "=F" | "=false" | "=FALSE" | "=False" => Some(false),
            _ => None,
        };
    }
    set
}

/// A text flag, given as `--name=value` or `--name value`.
fn value(arguments: &[&str], name: &str) -> Option<DefaultAccount> {
    let mut found = "";
    let mut arguments = arguments.iter();
    while let Some(argument) = arguments.next() {
        match named(argument, name) {
            Some("") => found = arguments.next().copied().unwrap_or_default(),
            Some(rest) => found = &rest[1..],
            None => {}
        }
    }
    if found.contains("$(") {
        return None;
    }
    Some(if found.is_empty() {
        DefaultAccount::Own
    } else {
        DefaultAccount::Named(found.to_owned())
    })
}

/// What follows `--name`: nothing, or `=` and a value.
fn named<'a>(argument: &'a str, name: &str) -> Option<&'a str> {
    argument
        .strip_prefix("--")?
        .strip_prefix(name)
        .filter(|rest| rest.is_empty() || rest.starts_with('='))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_flag_is_read_as_the_controller_reads_it() {
        let flag = "no-cross-namespace-refs";
        for (arguments, expected) in [
            (vec!["--log-level=info"], Some(false)),
            (vec!["--no-cross-namespace-refs"], Some(true)),
            (vec!["--no-cross-namespace-refs=true"], Some(true)),
            (vec!["--no-cross-namespace-refs=false"], Some(false)),
            (
                vec![
                    "--no-cross-namespace-refs=true",
                    "--no-cross-namespace-refs=false",
                ],
                Some(false),
            ),
            (vec!["--no-cross-namespace-refs-other=true"], Some(false)),
            (vec!["--no-cross-namespace-refs=$(LOCKED)"], None),
        ] {
            assert_eq!(switch(&arguments, flag), expected, "{arguments:?}");
        }
        let flag = "default-service-account";
        for (arguments, expected) in [
            (vec!["--log-level=info"], Some(DefaultAccount::Own)),
            (
                vec!["--default-service-account="],
                Some(DefaultAccount::Own),
            ),
            (
                vec!["--default-service-account=tenant"],
                Some(DefaultAccount::Named("tenant".to_owned())),
            ),
            (
                vec!["--default-service-account", "tenant"],
                Some(DefaultAccount::Named("tenant".to_owned())),
            ),
            (vec!["--default-service-account=$(ACCOUNT)"], None),
        ] {
            assert_eq!(value(&arguments, flag), expected, "{arguments:?}");
        }
    }

    #[test]
    fn shards_that_differ_leave_the_flag_unknown() {
        assert_eq!(agreed([Some(true), Some(true)].into_iter()), Some(true));
        assert_eq!(agreed([Some(true), Some(false)].into_iter()), None);
        assert_eq!(agreed([Some(true), None].into_iter()), None);
        assert_eq!(agreed(std::iter::empty::<Option<bool>>()), None);
    }
}
