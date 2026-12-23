//! Delivery traces exported from `tauri-dev-mock-delivery.ts`.
use super::*;
use kubecove_lib::models::{DeliveryIdentity, DeliveryTrace, DeliveryTraceTarget};

#[derive(Deserialize)]
pub(super) struct DeliveryTraces {
    scripted: Vec<DeliveryTrace>,
    /// What a target gets that asks for another UID than the live one.
    replaced: Vec<ReplacedTrace>,
    /// Answers for every target without its own trace.
    other: DeliveryTrace,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReplacedTrace {
    live_uid: String,
    trace: DeliveryTrace,
}

impl Fixture {
    pub(super) fn delivery_trace_fixture(
        &self,
        context: String,
        target: DeliveryTraceTarget,
    ) -> Read<DeliveryTrace> {
        let is_target = |trace: &DeliveryTrace| {
            trace.cluster == context
                && trace.target.kind == target.kind
                && trace.target.namespace == target.namespace
                && trace.target.name == target.name
        };
        let traces = &self.delivery_traces;
        let replaced = traces.replaced.iter().find(|replaced| {
            is_target(&replaced.trace)
                && (target.uid.as_ref()).is_some_and(|uid| *uid != replaced.live_uid)
        });
        let namespace = target.namespace.as_deref();
        let composed = self
            .named_case(&context, &target.kind, namespace, &target.name)
            .and_then(|case| case.delivery.as_ref());
        let found = replaced.map(|replaced| &replaced.trace).or_else(|| {
            composed
                .into_iter()
                .chain(self.rollout_deliveries())
                .chain(&traces.scripted)
                .find(|trace| is_target(trace))
        });
        let mut trace = found.unwrap_or(&self.delivery_traces.other).clone();
        let key = format!(
            "{}/{}/{}",
            target.kind,
            target.namespace.as_deref().unwrap_or_default(),
            target.name
        );
        if trace.identity != DeliveryIdentity::Replaced {
            trace.identity = if target.uid.is_some() {
                DeliveryIdentity::Verified
            } else {
                DeliveryIdentity::NameOnly
            };
        }
        trace.cluster.clone_from(&context);
        trace.target.cluster.clone_from(&context);
        trace.target.api_version = target.api_version;
        trace.target.kind = target.kind;
        trace.target.namespace = target.namespace;
        trace.target.name = target.name;
        trace.target.uid = target.uid;
        self.timing
            .read("get_delivery_trace", &context, &key, trace)
    }
}
