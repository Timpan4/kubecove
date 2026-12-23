import { configureCoverage } from "../../../src/lib/tauri-dev-mock-coverage";
import { ROLLOUT_DEPLOYMENT, ROLLOUT_POD } from "../../../src/lib/tauri-dev-mock-rollout";
import type { DeliveryTrace } from "../../../src/lib/delivery-types";
import type { RolloutDiagnosis } from "../../../src/lib/rollout-types";
import type { TauriClient } from "../../../src/lib/tauri";
import type { ResourceDetailsFull } from "../../../src/lib/types";

/** The stuck rollout under each script, with its delivery where a script changes it, by the object it is read from, with the details of its Pod. */
export async function exportRollouts(client: TauriClient) {
	const cases = [];
	try {
		for (const script of ["base", "rollout-denied", "rollout-recovered", "rollout-restarted", "rollout-replaced", "rollout-not-ready"]) {
			configureCoverage(script);
			for (const [kind, name] of [["Deployment", ROLLOUT_DEPLOYMENT], ["Pod", ROLLOUT_POD]]) {
				const args = { clusterContext: "mock-dev", kind, name, namespace: "operations" };
				const result = await client.invoke<RolloutDiagnosis>("get_rollout_diagnosis", args);
				const details = kind === "Pod" ? await client.invoke<ResourceDetailsFull>("get_resource_details", args) : undefined;
				const delivery = ["rollout-denied", "rollout-recovered", "rollout-not-ready"].includes(script)
					? await client.invoke<DeliveryTrace>("get_delivery_trace", { clusterContext: "mock-dev", target: { role: "workload", kind, namespace: "operations", name } })
					: undefined;
				cases.push({ script, kind, name, result, details, delivery });
			}
		}
	} finally { configureCoverage("base"); }
	return cases;
}
