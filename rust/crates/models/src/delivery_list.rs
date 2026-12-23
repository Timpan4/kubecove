//! What one row of an existing Argo CD or Flux list says about its delivery.
//!
//! The facts stay separate: none is derived from another, and no score combines them. `problem`
//! only groups rows, and names what the list alone can establish.

use serde::{Deserialize, Serialize};
use std::borrow::Cow;

/// Why a delivery needs a look, worst first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DeliveryProblem {
    /// The controller tried and reports a failure.
    Failed,
    /// It waits for a source or a dependency that is not ready.
    Blocked,
    /// The list does not establish what is pending or why.
    Unverified,
    /// A person or a policy holds it on purpose.
    Held,
    InProgress,
    /// The controller's last report shows no problem. That is not proof of delivery.
    NoneReported,
}

/// Who a delivery belongs to, from its own spec or labels.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeliveryListOwner {
    /// `AppProject`, `Application`, `Kustomization` or `HelmRelease`.
    pub kind: Cow<'static, str>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub namespace: Option<String>,
    pub name: String,
}

/// Ready-to-show facts of one Application, Kustomization or `HelmRelease`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeliveryListFacts {
    pub problem: DeliveryProblem,
    /// One or two sentences on why, without credentials.
    pub reason: Cow<'static, str>,
    /// Absent for an Application, whose row has Argo CD's own word in `sync_status`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sync: Option<Cow<'static, str>>,
    pub readiness: Cow<'static, str>,
    pub suspension: Cow<'static, str>,
    /// Whether the report covers the current spec.
    pub freshness: Cow<'static, str>,
    /// What the controller reports about the workloads. `KubeCove` read no workload for it.
    /// Absent for an Application, whose row has it in `health_status`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workload_health: Option<Cow<'static, str>>,
    /// When the controller last compared, where it records that.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reported_at: Option<String>,
    /// Absent for an Application, which belongs to the `project` in its row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<DeliveryListOwner>,
}
