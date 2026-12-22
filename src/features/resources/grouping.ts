import { createGitOpsOwnershipGrouper } from "@/lib/gitops-ownership-evidence";
import { OTHER_RESOURCE_KINDS } from "@/lib/resource-kind-order";
import type { ResourceSummary } from "@/lib/types";
import { resourceTypeGroupCollapseKey } from "./helpers";

// The user's kind order decides group order; kinds it does not list share the
// "other kinds" slot. The column sort orders rows inside groups and ties.
export function kindGroupRank(row: ResourceSummary, kindOrder: readonly string[]): number {
	const index = kindOrder.indexOf(row.kind);
	if (index !== -1) return index;
	const other = kindOrder.indexOf(OTHER_RESOURCE_KINDS);
	return other === -1 ? kindOrder.length : other;
}

export function pageGitOpsGroupCounts(
	rows: ResourceSummary[],
	groupedByGitOps: boolean,
	multiContext = false,
): Map<string, number> {
	const counts = new Map<string, number>();
	if (!groupedByGitOps) return counts;
	const groupFor = createGitOpsOwnershipGrouper(multiContext);
	for (const row of rows) {
		const { label } = groupFor(row);
		counts.set(label, (counts.get(label) ?? 0) + 1);
	}
	return counts;
}

/** Rows per kind group row, keyed by `resourceTypeGroupCollapseKey`. */
export function pageTypeGroupCounts(
	rows: ResourceSummary[],
	groupedByGitOps: boolean,
	multiContext = false,
): Map<string, number> {
	const counts = new Map<string, number>();
	for (const row of rows) {
		const key = resourceTypeGroupCollapseKey(row, groupedByGitOps, multiContext);
		counts.set(key, (counts.get(key) ?? 0) + 1);
	}
	return counts;
}
