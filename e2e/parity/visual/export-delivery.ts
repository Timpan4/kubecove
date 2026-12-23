import type { DeliveryTrace } from "../../../src/lib/delivery-types";
import { deliveryObjects, scriptedDeliveryTargets } from "../../../src/lib/tauri-dev-mock-delivery";
import { comparedDeliveryObjects, comparedDeliveryTargets } from "../../../src/lib/tauri-dev-mock-delivery-compare";
import type { createDevMockTauriClient } from "../../../src/lib/tauri-dev-mocks";
import type { ResourceDetailsFull } from "../../../src/lib/types";

/**
 * The delivery traces of the browser mocks, and the details of the objects only a trace opens.
 * `other` answers for every target without its own trace. The GPUI fixture fills in the target it was asked for.
 */
export async function exportDelivery(client: ReturnType<typeof createDevMockTauriClient>) {
	const read = (kind: string, namespace: string, name: string, clusterContext = "mock-dev") =>
		client.invoke<DeliveryTrace>("get_delivery_trace", { clusterContext, target: { role: "workload", kind, namespace, name } });
	const scripted: DeliveryTrace[] = [];
	for (const [context, key] of [...comparedDeliveryTargets(), ...scriptedDeliveryTargets().map((key) => ["mock-dev", key])]) {
		const [kind, namespace, name] = key.split("/");
		scripted.push(await read(kind, namespace, name, context));
	}
	const details: ResourceDetailsFull[] = [];
	for (const { kind, name, namespace, cluster: clusterContext } of [...deliveryObjects, ...comparedDeliveryObjects]) {
		details.push(await client.invoke<ResourceDetailsFull>("get_resource_details", { clusterContext, kind, name, namespace }));
	}
	// What a target gets that asks for another UID than the live one.
	const replaced: { liveUid: string; trace: DeliveryTrace }[] = [];
	for (const { apiVersion, kind, namespace, name, uid } of deliveryObjects) {
		if (!uid) continue;
		const target = { role: "workload", apiVersion, kind, namespace, name, uid: "another-uid" };
		replaced.push({ liveUid: uid, trace: await client.invoke<DeliveryTrace>("get_delivery_trace", { clusterContext: "mock-dev", target }) });
	}
	return { traces: { scripted, replaced, other: await read("Pod", "default", "unclaimed") }, details };
}
