import type { CostAllocation, CostAllocationRequest, CostAllocationRow, CostWorkload } from "@/lib/external-metrics-types";
import type { ResourceSummary } from "@/lib/types";

// Text of the cost views. A missing amount always reads as missing, never as zero.

const HOUR = 3_600;
export const COST_RANGES = [
	{ value: "24h", label: "24 hours", hours: 24 },
	{ value: "7d", label: "7 days", hours: 168 },
	{ value: "30d", label: "30 days", hours: 720 },
] as const;
export type CostRange = (typeof COST_RANGES)[number]["value"];

/** Whole hours, which is the resolution of OpenCost. */
export function costWindow(range: CostRange, nowMs: number): Pick<CostAllocationRequest, "start" | "end"> {
	const end = Math.floor(nowMs / 1000 / HOUR) * HOUR;
	return { start: end - (COST_RANGES.find(({ value }) => value === range)?.hours ?? 24) * HOUR, end };
}

export const NOT_AVAILABLE = "Not available";
const GIB = 1024 ** 3;

function amount(value: number | null, unit: string, format = (known: number) => String(Number(known.toFixed(2)))): string {
	if (value === null) return NOT_AVAILABLE;
	return `${value > 0 && value < 0.01 ? "<0.01" : format(value)}${unit && ` ${unit}`}`;
}

export const costText = (value: number | null, currency = "") => amount(value, currency, (known) => known.toFixed(2));

export function costRowName({ namespace, workloadKind, workloadName }: CostAllocationRow): string {
	const workload = [workloadKind, workloadName].filter(Boolean).join(" ");
	return [namespace, workload].filter(Boolean).join(" / ") || "Not allocated";
}

/** CPU, memory, cost and covered, in column order. */
export function costCells({ cpuCoreHours, memoryByteHours, cost, covered }: CostAllocationRow, currency?: string): string[] {
	return [
		amount(cpuCoreHours, "core hours"),
		amount(memoryByteHours === null ? null : memoryByteHours / GIB, "GiB hours"),
		costText(cost, currency),
		// Rounds down: a window with a small gap is not fully covered.
		covered === null ? NOT_AVAILABLE : `${Math.floor(covered * 100 + 1e-9)}%`,
	];
}

export function idleCostText({ idleCost, currency }: Pick<CostAllocation, "idleCost" | "currency">): string {
	return idleCost === null ? "Idle cost not available." : `Idle cost of the cluster: ${costText(idleCost, currency)}`;
}

type CostTarget = Pick<ResourceSummary, "kind" | "namespace" | "name">;

export interface WorkloadCostView {
	rows: CostAllocationRow[];
	/** Whose cost the rows are when it is not the object's own, or why there are none. */
	note?: string;
}

/**
 * The rows of an object, or else of its nearest owner that OpenCost knows. OpenCost has no rows for
 * Pods, so the note says that the cost belongs to the owner.
 */
export function workloadCost({ rows, owners = [], ownersMessage }: Pick<CostAllocation, "rows" | "owners" | "ownersMessage">, { kind, namespace, name }: CostTarget): WorkloadCostView {
	const rowsOf = (owner: CostWorkload) => rows.filter((row) =>
		row.namespace === namespace && row.workloadKind?.toLowerCase() === owner.kind.toLowerCase() && row.workloadName === owner.name);
	const own = rowsOf({ kind, name });
	if (own.length || !rows.length) return { rows: own };
	for (const owner of owners) {
		const found = rowsOf(owner);
		if (found.length) return { rows: found, note: `This is the cost of ${owner.kind} ${owner.name} with all its Pods, not of ${kind} ${name} alone.` };
	}
	const none = `OpenCost has no row for ${kind} ${name}`;
	if (ownersMessage) return { rows: [], note: `${none} in this window. The workload that owns it is not known, so its cost is not shown. ${ownersMessage}` };
	if (owners.length) return { rows: [], note: `${none} or its owners in this window: ${owners.map((owner) => `${owner.kind} ${owner.name}`).join(", ")}.` };
	return { rows: [], note: `${none} in this window. It reports cost for the workload that owns the Pods.` };
}
