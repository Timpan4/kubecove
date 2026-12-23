//! Exported rollout diagnoses. Any object without a case has no rollout.
use super::*;
use kubecove_lib::models::{DeliveryTrace, RolloutDiagnosis, RolloutState};

#[derive(Clone, Deserialize)]
pub struct RolloutCase {
    script: String,
    kind: String,
    name: String,
    result: RolloutDiagnosis,
    /// Set where the script changes the delivery of the same objects.
    #[serde(default)]
    delivery: Option<DeliveryTrace>,
    /// The Pod's details under the same script.
    #[serde(default)]
    details: Option<ResourceDetailsFull>,
}

impl Fixture {
    /// `coverageDelivery`: the traces that the active script changes.
    pub(super) fn rollout_deliveries(&self) -> impl Iterator<Item = &DeliveryTrace> {
        let script = self.coverage_script();
        self.rollouts
            .iter()
            .filter(move |case| case.script == script)
            .filter_map(|case| case.delivery.as_ref())
    }

    /// `mockRolloutDetails`: the rollout's Pod as the active script leaves it.
    pub(super) fn rollout_details(
        &self,
        resource: &ResourceSummary,
    ) -> Option<ResourceDetailsFull> {
        let script = self.coverage_script();
        self.rollouts
            .iter()
            .find(|case| {
                case.script == script
                    && case.kind == resource.kind
                    && case.name == resource.name
                    && case.result.cluster == resource.cluster
            })?
            .details
            .clone()
    }

    pub(super) fn rollout_fixture(&self, resource: ResourceSummary) -> Read<RolloutDiagnosis> {
        let cases: Vec<_> = self
            .rollouts
            .iter()
            .filter(|case| {
                case.kind == resource.kind
                    && case.name == resource.name
                    && case.result.cluster == resource.cluster
            })
            .cloned()
            .collect();
        let script = self.coverage_script();
        let composed = self
            .diagnosis_case(&resource)
            .and_then(|case| case.rollout.clone());
        let context = resource.cluster.clone();
        let read = Box::pin(async move {
            if let Some(composed) = composed {
                return Ok(composed);
            }
            let named = |script: &str| cases.iter().find(|case| case.script == script);
            Ok(named(&script)
                .or_else(|| named("base"))
                .map_or_else(|| not_applicable(&resource), |case| case.result.clone()))
        });
        self.timing.wrap("get_rollout_diagnosis", &context, read)
    }
}

fn not_applicable(resource: &ResourceSummary) -> RolloutDiagnosis {
    RolloutDiagnosis {
        cluster: resource.cluster.clone(),
        namespace: resource.namespace.clone().unwrap_or_default(),
        state: RolloutState::NotApplicable,
        summary: String::new(),
        health: Default::default(),
        deployment: None,
        replicas: None,
        conditions: vec![],
        new_revision: None,
        last_available: None,
        failures: vec![],
        events: vec![],
        gaps: vec![],
        next: vec![],
        observed: vec![],
        unobserved_pods: 0,
    }
}
