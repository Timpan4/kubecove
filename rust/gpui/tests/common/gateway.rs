//! Gateway API objects, which only the `gateway-api` shell phase serves.
use super::*;
use kubecove_lib::models::{DiscoveredResourceKind, GatewayInspection};

#[derive(Default, Deserialize)]
pub(super) struct GatewayFixture {
    kinds: Vec<DiscoveredResourceKind>,
    resources: Vec<ResourceSummary>,
    details: Vec<ResourceDetailsFull>,
    inspections: Vec<GatewayInspection>,
}

impl Fixture {
    // Only the parity runner scripts Gateway API objects.
    #[allow(dead_code)]
    pub fn add_gateway_api(&mut self) {
        let current = self.gateway.inspections.first().map(|item| &item.cluster);
        self.resources.extend(
            self.gateway
                .resources
                .iter()
                .filter(|row| Some(&row.cluster) == current)
                .cloned(),
        );
        self.context_resources
            .append(&mut self.gateway.resources.clone());
        self.kinds.append(&mut self.gateway.kinds.clone());
        self.details.append(&mut self.gateway.details.clone());
    }

    pub(super) fn gateway_inspection_fixture(
        &self,
        resource: ResourceSummary,
    ) -> Read<GatewayInspection> {
        let found = self
            .gateway
            .inspections
            .iter()
            .find(|item| {
                item.cluster == resource.cluster
                    && item.kind == resource.kind
                    && Some(&item.namespace) == resource.namespace.as_ref()
                    && item.name == resource.name
            })
            .cloned();
        let read = self.timing.read(
            "get_gateway_inspection",
            &resource.cluster,
            resource.namespace.as_deref().unwrap_or_default(),
            found,
        );
        Box::pin(async move {
            read.await?.ok_or_else(|| {
                AppError::new("No fixture Gateway inspection", AppErrorKind::NotFound)
            })
        })
    }
}
