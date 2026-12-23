import type { ResourceSummary } from "@/lib/types";

const INVENTORY_KINDS = new Set(["PodDisruptionBudget", "ResourceQuota"]);

/** The facts shown in place of a health badge for built-in kinds that have no health state. */
export function inventoryStatus(row: Pick<ResourceSummary, "kind" | "dynamic" | "status">): string | null {
	return INVENTORY_KINDS.has(row.kind) && !row.dynamic ? row.status || null : null;
}
