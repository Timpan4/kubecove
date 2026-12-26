import type { AccessExplanation, CapacityChain } from "../../../src/lib/access-capacity-types";
import {
	ACCESS_CAPACITY_STATES,
	type AccessCapacityState,
	accessExplanationMock,
	capacityChainMock,
	configureAccessCapacity,
} from "../../../src/lib/tauri-dev-mock-access-capacity";

const WORKLOADS = [
	["Pod", "reports-worker-6c9d7f5b44-tq8zn"],
	["Deployment", "exports-api"],
	["Deployment", "payments-api"],
] as const;

interface StateExport {
	state: AccessCapacityState;
	/** The answer for `get deployments.apps payments-api in payments`. */
	access: AccessExplanation;
	chains: CapacityChain[];
}

/** Fixture for the GPUI driver. Access explanation, the capacity chain and grouped topology. */
export function exportAccessCapacity(clusterContext: string) {
	const states = ACCESS_CAPACITY_STATES.map((state): StateExport => {
		configureAccessCapacity(state);
		const target = { kind: "resource", verb: "get", apiGroup: "apps", resource: "deployments", namespace: "payments", name: "payments-api" } as const;
		return {
			state,
			access: accessExplanationMock({ clusterContext, target }),
			chains: WORKLOADS.map(([kind, name]) => capacityChainMock({ clusterContext, kind, name, namespace: "payments" })),
		};
	});
	configureAccessCapacity("base");
	return { states };
}
