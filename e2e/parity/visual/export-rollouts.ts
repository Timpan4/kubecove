import { configureCoverage } from "../../../src/lib/tauri-dev-mock-coverage";
import { ROLLOUT_DEPLOYMENT, ROLLOUT_POD } from "../../../src/lib/tauri-dev-mock-rollout";
import type { DeliveryTrace } from "../../../src/lib/delivery-types";
import type { RolloutDiagnosis } from "../../../src/lib/rollout-types";
import type { TauriClient } from "../../../src/lib/tauri";

/** The stuck rollout under each script, with its delivery where a script changes it, by the object it is read from. */
export async function exportRollouts(client: TauriClient) {
	const cases = [];
	try {
		for (const script of ["base", "rollout-denied", "rollout-recovered"]) {
			configureCoverage(script);
			for (const [kind, name] of [["Deployment", ROLLOUT_DEPLOYMENT], ["Pod", ROLLOUT_POD]]) {
				const args = { clusterContext: "mock-dev", kind, name, namespace: "operations" };
				const result = await client.invoke<RolloutDiagnosis>("get_rollout_diagnosis", args);
				const delivery = script === "rollout-denied"
					? await client.invoke<DeliveryTrace>("get_delivery_trace", { clusterContext: "mock-dev", target: { role: "workload", kind, namespace: "operations", name } })
					: undefined;
				cases.push({ script, kind, name, result, delivery });
			}
		}
	} finally { configureCoverage("base"); }
	return cases;
}
