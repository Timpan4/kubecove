//! The `NetworkPolicies` that select the matched Pods. Their rules are not evaluated.

use super::{Builder, Code, Listing, Severity, finding, object};
use crate::models::PathObject;
use k8s_openapi::api::networking::v1::NetworkPolicy;
use kube::core::{Selector, SelectorExt};
use std::collections::BTreeMap;

impl Builder<'_> {
    pub(super) fn policies(&mut self) {
        if self.active_pods.is_empty() {
            return;
        }
        let evidence = self.evidence;
        let (value, objects) = match evidence.policies {
            Listing::NotRead => return,
            Listing::Unreadable(reason) => {
                self.after_ports.push(finding(
                    Code::ReadIncomplete,
                    Severity::Unverified,
                    format!(
                        "NetworkPolicies could not be listed: {reason}. Whether one selects these Pods is unverified."
                    ),
                    None,
                ));
                (format!("Unverified: {reason}"), Vec::new())
            }
            Listing::Read { items, truncated } => {
                let objects: Vec<_> = items
                    .iter()
                    .filter_map(|policy| self.selecting_policy(policy))
                    .collect();
                let scope = match (*truncated, self.pods_truncated) {
                    (true, _) => " More policies exist.",
                    (false, true) => " Only the listed Pods were compared.",
                    (false, false) => "",
                };
                let value = match objects.len() {
                    0 if *truncated => {
                        format!("None of the policies read selects these Pods.{scope}")
                    }
                    0 => format!("None selects these Pods.{scope}"),
                    1 => format!(
                        "1 selects these Pods and may restrict traffic. Not evaluated.{scope}"
                    ),
                    n => format!(
                        "{n} select these Pods and may restrict traffic. Not evaluated.{scope}"
                    ),
                };
                (value, objects)
            }
        };
        self.step("NetworkPolicies", value, objects);
    }

    fn selecting_policy(&self, policy: &NetworkPolicy) -> Option<PathObject> {
        let spec = policy.spec.as_ref()?;
        let none = BTreeMap::new();
        // A selector this client cannot parse stays listed: it may select the Pods.
        let selector = match &spec.pod_selector {
            Some(selector) => Selector::try_from(selector.clone()).ok(),
            None => Some(Selector::default()),
        };
        let selects = self.active_pods.iter().any(|pod| {
            let labels = pod.metadata.labels.as_ref().unwrap_or(&none);
            selector
                .as_ref()
                .is_none_or(|selector| selector.matches(labels))
        });
        if !selects {
            return None;
        }
        let types = spec.policy_types.clone().unwrap_or_else(|| {
            let mut types = vec!["Ingress".to_owned()];
            types.extend(spec.egress.as_ref().map(|_| "Egress".to_owned()));
            types
        });
        Some(PathObject {
            detail: Some(types.join(", ")),
            ..object(
                "networking.k8s.io/v1",
                "NetworkPolicy",
                self.evidence.namespace,
                &policy.metadata,
            )
        })
    }
}
