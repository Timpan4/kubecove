import { gatewayFixtureKinds, gatewayFixtureRows, gatewayInspections } from "../../../src/lib/tauri-dev-mock-gateway";
import { configureShellRead } from "../../../src/lib/tauri-dev-mock-shell";
import type { TauriClient } from "../../../src/lib/tauri-runtime";
import type { ResourceDetailsFull } from "../../../src/lib/types";

/** The Gateway API objects of the `gateway-api` shell phase, kept apart from the rows every scenario lists. */
export async function exportGateway(client: TauriClient) {
	const resources = gatewayFixtureRows.map((row) => ({ ...row, cluster: "mock-dev" }));
	const details: ResourceDetailsFull[] = [];
	// Outside the phase the mock serves another object's details for these rows.
	configureShellRead("gateway-api");
	try {
		for (const summary of resources) {
			const read = await client.invoke<ResourceDetailsFull>("get_dynamic_resource_details", { clusterContext: summary.cluster, kind: summary.kind, name: summary.name, namespace: summary.namespace });
			details.push({ ...read, summary });
		}
	} finally {
		configureShellRead("ready");
	}
	return { kinds: gatewayFixtureKinds, resources, details, inspections: gatewayInspections };
}
