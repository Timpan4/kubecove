//! Controllers that are not running, from the controller panel's own read.
use crate::models::{
    DeliveryObjectRef, GitOpsCauseKind, GitOpsControllerInstance, GitOpsControllerState,
    GitOpsFailureCause, GitOpsProvider,
};

/// A component without one ready replica.
pub(super) struct Outage {
    pub(super) namespace: String,
    pub(super) component: String,
    pub(super) object: Option<DeliveryObjectRef>,
    pub(super) since: Option<String>,
}

/// The outages of one instance. A component with several workloads, such as shards, is out only
/// when none of them has a ready replica, because nothing says which objects a shard holds.
pub(super) fn outages(cluster: &str, instance: &GitOpsControllerInstance) -> Vec<Outage> {
    let mut found: Vec<Outage> = Vec::new();
    for controller in &instance.controllers {
        let runs = instance.controllers.iter().any(|other| {
            other.component == controller.component
                && (other.ready_replicas > 0 || other.state == GitOpsControllerState::Unknown)
        });
        if runs
            || found
                .iter()
                .any(|known| known.component == controller.component)
        {
            continue;
        }
        found.push(Outage {
            namespace: controller.namespace.clone(),
            component: controller.component.clone(),
            object: Some(DeliveryObjectRef {
                cluster: cluster.to_owned(),
                api_version: Some("apps/v1".into()),
                kind: controller.kind.clone(),
                namespace: Some(controller.namespace.clone()),
                name: controller.name.clone(),
                uid: controller.uid.clone(),
            }),
            since: controller.last_transition.clone(),
        });
    }
    let absent = instance.absent.iter().filter(|absent| absent.expected);
    found.extend(absent.map(|absent| Outage {
        namespace: instance.namespace.clone(),
        component: absent.component.clone(),
        object: None,
        since: None,
    }));
    found
}

pub(super) fn id(provider: GitOpsProvider, namespace: &str, component: &str) -> String {
    let provider = match provider {
        GitOpsProvider::Argo => "argo",
        GitOpsProvider::Flux => "flux",
    };
    format!("{provider}:controller:{namespace}/{component}")
}

pub(super) fn cause(
    provider: GitOpsProvider,
    namespace: &str,
    component: &str,
    object: Option<DeliveryObjectRef>,
) -> GitOpsFailureCause {
    GitOpsFailureCause {
        provider,
        kind: GitOpsCauseKind::Controller,
        label: format!("{component} in {namespace}"),
        object,
    }
}

impl Outage {
    /// `result` says what does not happen meanwhile.
    pub(super) fn message(&self, result: &str) -> String {
        let state = if self.object.is_some() {
            "is not ready"
        } else {
            "was not found"
        };
        format!(
            "{} in {} {state}, so {result}.",
            self.component, self.namespace
        )
    }
}
