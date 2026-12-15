import { argoResourceIdentityKey } from "@/features/gitops/argo-workspace-model";
import {
	gitOpsOwnership,
	gitOpsOwnershipFilters,
	gitOpsOwnershipGroup,
	inheritGitOpsOwnership,
} from "@/lib/gitops-ownership-evidence";
import { resourceHealthAssessment } from "@/lib/resource-health";
import { looseResourceKey, resourceKey } from "@/lib/resource-identity";
import {
	defaultResourceKindLanes,
	resourceKindOrder,
} from "@/lib/resource-kind-order";
import { resourceMetricFor, type ResourceMetricIndex } from "@/lib/resource-metrics";
import { isNumber } from "@/lib/type-guards";
import type { ResourceSummary } from "@/lib/types";
import { PAGE_SIZE } from "./constants";
import { kindGroupRank } from "./grouping";
import { buildResourceTableEntries } from "./resourceTableEntries";
import {
	buildResourceHealthSummary,
	buildResourceSearchIndex,
	filterResourceSearchIndex,
	filterResourcesByHealth,
} from "./helpers";
import type {
	ResourceSort,
	ResourceSortColumn,
	ResourceTableDisplay,
	ResourceTableMembership,
	ResourceTableModel,
	ResourceTablePage,
	ResourceTableProjection,
	ResourceTableState,
} from "./resourceTableTypes";

export type {
	ResourceSort,
	ResourceSortColumn,
	ResourceTableEntry,
	ResourceTableModel,
	ResourceTableProjection,
	ResourceTableState,
} from "./resourceTableTypes";

const DEFAULT_KIND_ORDER = resourceKindOrder(defaultResourceKindLanes());
const sortCollator = new Intl.Collator(undefined, {
	numeric: true,
	sensitivity: "base",
});
const nameCollator = new Intl.Collator();

function valueForSort(
	row: ResourceSummary,
	column: ResourceSortColumn,
	metrics?: ResourceMetricIndex,
): string | number {
	switch (column) {
		case "context":
			return row.cluster;
		case "namespace":
			return row.namespace ?? "";
		case "kind":
			return row.kind;
		case "status":
			return resourceHealthAssessment(row)?.state ?? "assessmentUnavailable";
		case "ready":
			return row.ready ?? "";
		case "restarts":
			return row.restarts ?? -1;
		case "age":
			return row.createdAt ?? row.age;
		case "cpu":
			return resourceMetricFor(metrics, row, row.metrics)?.cpuMillicores ?? -1;
		case "memory":
			return resourceMetricFor(metrics, row, row.metrics)?.memoryBytes ?? -1;
		default:
			return row.name;
	}
}

// Sort tie rule, in both directions: name, then workspace context rank, then input
// order. Without the rank, a watch refetch of one context could reorder
// same-named rows of two contexts by merge order. A context outside the
// workspace ranks last.
export function sortResourceTableRows(
	rows: ResourceSummary[],
	sort: ResourceSort,
	contexts: readonly string[] = [],
	metrics?: ResourceMetricIndex,
): ResourceSummary[] {
	const ranks = contexts.length ? new Map(contexts.map((context, index) => [context, index])) : undefined;
	const decorated = [];
	for (const row of rows) {
		const value = valueForSort(row, sort.id, metrics);
		// Classify each key once rather than on every comparison.
		decorated.push({ row, value, numeric: isNumber(value) ? value : undefined, rank: ranks?.get(row.cluster) ?? contexts.length });
	}
	decorated.sort((left, right) => {
		const compare = left.numeric !== undefined && right.numeric !== undefined
			? left.numeric - right.numeric
			: sortCollator.compare(String(left.value), String(right.value));
		if (compare !== 0) return sort.desc ? -compare : compare;
		return nameCollator.compare(left.row.name, right.row.name) || left.rank - right.rank;
	});
	const sorted = [];
	for (const entry of decorated) sorted.push(entry.row);
	return sorted;
}

function kindGroupedRows(
	rows: ResourceSummary[],
	rankForGroup: (firstRow: ResourceSummary) => number,
	out: ResourceSummary[],
): void {
	const groups = new Map<string, { rank: number; rows: ResourceSummary[] }>();
	for (const row of rows) {
		const group = groups.get(row.kind);
		if (group) group.rows.push(row);
		else groups.set(row.kind, { rank: rankForGroup(row), rows: [row] });
	}
	// Stable sort: equal ranks keep the column-sort order of their first row.
	const ranked = Array.from(groups.values()).sort(
		(left, right) => left.rank - right.rank,
	);
	for (const group of ranked) {
		for (const row of group.rows) out.push(row);
	}
}

function gitOpsGroupedRows(
	rows: ResourceSummary[],
	kindOrder: readonly string[],
	multiContext: boolean,
	showKinds: boolean,
	preferredGitOpsResourceKeys?: ReadonlySet<string>,
): ResourceSummary[] {
	const isPreferred = (row: ResourceSummary) =>
		isPreferredGitOpsResource(row, preferredGitOpsResourceKeys);
	let ordered = rows;
	if (showKinds && preferredGitOpsResourceKeys?.size) {
		const preferred: ResourceSummary[] = [];
		const others: ResourceSummary[] = [];
		for (const row of rows) (isPreferred(row) ? preferred : others).push(row);
		for (const row of others) preferred.push(row);
		ordered = preferred;
	}
	const ownershipGroups = new Map<
		string,
		{ rank: number; rows: ResourceSummary[] }
	>();
	for (const row of ordered) {
		const { label, rank } = gitOpsOwnershipGroup(row, multiContext);
		const group = ownershipGroups.get(label);
		if (group) {
			group.rows.push(row);
			if (!showKinds && isPreferred(row)) group.rank = -1;
		} else
			ownershipGroups.set(label, {
				rank: isPreferred(row) ? -1 : rank,
				rows: [row],
			});
	}
	const rankedOwnershipGroups = Array.from(ownershipGroups.values()).sort(
		(left, right) => left.rank - right.rank,
	);
	const grouped: ResourceSummary[] = [];
	for (const { rank, rows: ownershipRows } of rankedOwnershipGroups) {
		if (!showKinds) {
			for (const row of ownershipRows) grouped.push(row);
			continue;
		}
		// Only a group led by a preferred row can contain preferred rows to lift.
		kindGroupedRows(
			ownershipRows,
			(row) =>
				rank === -1 && isPreferred(row) ? -1 : kindGroupRank(row, kindOrder),
			grouped,
		);
	}
	return grouped;
}

function isPreferredGitOpsResource(
	row: ResourceSummary,
	preferredKeys?: ReadonlySet<string>,
): boolean {
	if (!preferredKeys?.size) return false;
	const key = argoResourceIdentityKey(row);
	return key !== null && preferredKeys.has(key);
}

function typeGroupedRows(
	rows: ResourceSummary[],
	kindOrder: readonly string[],
): ResourceSummary[] {
	const grouped: ResourceSummary[] = [];
	kindGroupedRows(rows, (row) => kindGroupRank(row, kindOrder), grouped);
	return grouped;
}

/**
 * `multiContext`, for workspaces with more than one context: search also
 * matches each row's context name, and owner and Helm groups and owner
 * filters stay inside one context.
 */
export function buildResourceTableProjection(
	rows: ResourceSummary[],
	multiContext = false,
): ResourceTableProjection {
	const inheritedRows = inheritGitOpsOwnership(rows);
	return {
		searchIndex: buildResourceSearchIndex(inheritedRows, multiContext),
		gitOpsFilters: gitOpsOwnershipFilters(inheritedRows, multiContext),
		multiContext,
	};
}

export function buildResourceTableMembership(
	projection: ResourceTableProjection,
	state: Pick<ResourceTableState, "search" | "gitOpsFilter" | "healthFilter" | "contextFilter">,
): ResourceTableMembership {
	const searchedRows = filterResourceSearchIndex(
		projection.searchIndex,
		state.search,
		state.gitOpsFilter,
	);
	// The Context filter narrows display only; every context is still read.
	const contextFilter = state.contextFilter;
	const scopedRows = contextFilter?.size
		? searchedRows.filter((row) => contextFilter.has(row.cluster))
		: searchedRows;
	const filteredRows = filterResourcesByHealth(scopedRows, state.healthFilter);
	const groupedByGitOps = filteredRows.some(
		(row) => gitOpsOwnership(row) !== null,
	);
	return {
		scopedRows,
		filteredRows,
		groupedByGitOps,
		multiContext: projection.multiContext,
		gitOpsFilters: projection.gitOpsFilters,
		healthSummary: buildResourceHealthSummary(scopedRows),
	};
}

export function buildResourceTableDisplayFromMembership(
	membership: ResourceTableMembership,
	sortedRows: ResourceSummary[],
	state: Pick<ResourceTableState, "kindOrder" | "preferredGitOpsResourceKeys" | "grouping">,
): ResourceTableDisplay {
	const kindOrder = state.kindOrder ?? DEFAULT_KIND_ORDER;
	const grouping = state.grouping ?? "ownerKind";
	let displayRows = sortedRows;
	if (grouping !== "flat" && membership.groupedByGitOps) {
		displayRows = gitOpsGroupedRows(
			sortedRows,
			kindOrder,
			membership.multiContext,
			grouping === "ownerKind",
			state.preferredGitOpsResourceKeys,
		);
	} else if (grouping === "ownerKind") {
		displayRows = typeGroupedRows(sortedRows, kindOrder);
	}
	const pageCount = Math.max(1, Math.ceil(displayRows.length / PAGE_SIZE));
	const exact = new Map<string, ResourceSummary>();
	const loose = new Map<string, ResourceSummary | undefined>();
	const unversioned = new Map<string, ResourceSummary | undefined>();
	let indexed = false;
	function rowForResource(resource: ResourceSummary) {
		if (!indexed) {
			for (const row of displayRows) {
				const key = resourceKey(row),
					looseKey = looseResourceKey(row);
				if (!exact.has(key)) exact.set(key, row);
				loose.set(looseKey, loose.has(looseKey) ? undefined : row);
				if (row.apiVersion === undefined)
					unversioned.set(looseKey, unversioned.has(looseKey) ? undefined : row);
			}
			indexed = true;
		}
		return (
			exact.get(resourceKey(resource)) ??
			(resource.apiVersion === undefined ? loose : unversioned).get(
				looseResourceKey(resource),
			)
		);
	}
	return {
		...membership,
		grouping,
		displayRows,
		pageCount,
		totalRows: displayRows.length,
		rowForResource,
	};
}

export function buildResourceTableDisplay(
	projection: ResourceTableProjection,
	state: Omit<ResourceTableState, "pageIndex" | "collapsedGroups" | "selectedResource">,
): ResourceTableDisplay {
	const membership = buildResourceTableMembership(projection, state);
	return buildResourceTableDisplayFromMembership(
		membership,
		sortResourceTableRows(membership.filteredRows, state.sort, state.contexts),
		state,
	);
}

export function buildResourceTablePage(
	display: ResourceTableDisplay,
	pageIndex: number,
): ResourceTablePage {
	const safePageIndex = Math.min(pageIndex, display.pageCount - 1);
	const { displayRows } = display;
	const pageRows = displayRows.slice(
		safePageIndex * PAGE_SIZE,
		safePageIndex * PAGE_SIZE + PAGE_SIZE,
	);
	return {
		...display,
		pageRows,
		safePageIndex,
		columnVisibility: {
			ready: pageRows.some((row) => Boolean(row.ready)),
			restarts: pageRows.some((row) => row.restarts !== undefined),
			cpu: pageRows.some((row) => row.metrics?.cpuMillicores !== undefined),
			memory: pageRows.some((row) => row.metrics?.memoryBytes !== undefined),
			gitOps: pageRows.some((row) => gitOpsOwnership(row) !== null),
		},
	};
}

export function buildResourceTableModel(
	projection: ResourceTableProjection,
	state: ResourceTableState,
): ResourceTableModel {
	const page = buildResourceTablePage(
		buildResourceTableDisplay(projection, state),
		state.pageIndex,
	);
	const { rowForResource, ...model } = page;
	return {
		...model,
		entries: buildResourceTableEntries(
			{ ...model, rowForResource },
			state.collapsedGroups,
			state.selectedResource,
		),
	};
}
