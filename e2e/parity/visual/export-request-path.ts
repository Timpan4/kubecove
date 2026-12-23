import type { RequestPath } from "../../../src/lib/request-path-types";
import type { TauriClient } from "../../../src/lib/tauri-runtime";
import type { ResourceDetailsFull } from "../../../src/lib/types";

/** The details of the EndpointSlices that only a configured path opens. */
export async function exportPathSlices(client: TauriClient, paths: RequestPath[]) {
	const details = new Map<string, ResourceDetailsFull>();
	for (const { clusterContext, services } of paths) {
		for (const { kind, name, namespace } of services.flatMap((service) => service.steps.flatMap((step) => step.objects))) {
			const key = `${clusterContext}/${namespace}/${name}`;
			if (kind !== "EndpointSlice" || details.has(key)) continue;
			details.set(key, await client.invoke<ResourceDetailsFull>("get_dynamic_resource_details", { clusterContext, kind, name, namespace }));
		}
	}
	return [...details.values()];
}
