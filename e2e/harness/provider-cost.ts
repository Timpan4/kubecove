import type { CostRecording } from "../fixtures/providers/server";

const GiB = 1024 ** 3;
const hour = 3600;

/** What the recorded OpenCost answers. The same workload name exists in two namespaces at another price. */
export const costFixture = {
	namespaces: { first: "e2e-cost-a", second: "e2e-cost-b" },
	workload: "web",
	unpriced: "unpriced",
	hourlyCost: { first: 0.5, second: 2, idle: 0.25 },
	cpuCores: { first: 0.5, second: 1 },
	ramBytes: { first: GiB, second: 2 * GiB },
} as const;

/** Whole hours, so every query step is either inside the missing interval or outside it. */
export function costRecording(now: number): CostRecording {
	const end = Math.floor(now / hour) * hour;
	const { namespaces, workload, unpriced, hourlyCost, cpuCores, ramBytes } = costFixture;
	const entry = { cluster: "lab", controllerKind: "deployment" };
	return {
		gapStart: end - 14 * hour, gapEnd: end - 12 * hour,
		entries: [
			{ ...entry, namespace: namespaces.first, controller: workload, cpuCores: cpuCores.first, ramBytes: ramBytes.first, hourlyCost: hourlyCost.first },
			{ ...entry, namespace: namespaces.second, controller: workload, cpuCores: cpuCores.second, ramBytes: ramBytes.second, hourlyCost: hourlyCost.second },
			{ ...entry, namespace: namespaces.second, controller: unpriced, cpuCores: 0.1, ramBytes: GiB / 4, hourlyCost: null },
			{ cluster: "lab", cpuCores: 1, ramBytes: 4 * GiB, hourlyCost: hourlyCost.idle, idle: true },
		],
	};
}
