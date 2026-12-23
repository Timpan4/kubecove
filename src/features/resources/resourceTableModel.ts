import { argoResourceIdentityKey } from "@/features/gitops/argo-workspace-model";
import {
	createGitOpsOwnershipGrouper,
	gitOpsOwnershipFilters,
	type GitOpsOwnershipGroup,
	hasGitOpsOwnership,
	inheritGitOpsOwnership,
} from "@/lib/gitops-ownership-evidence";
import { collationRanks, numberRanks, numericGuess, orderByRank, type Ranks } from "@/lib/collation-ranks";
import { declaredTableColumns, isPrinterSortColumn, printerSortCell, printerSortColumn, printerSortNumbers } from "@/lib/printer-columns";
import { resourceHealthAssessment } from "@/lib/resource-health";
import { looseResourceKey, resourceKey } from "@/lib/resource-identity";
import {
	defaultResourceKindLanes,
	resourceKindOrder,
} from "@/lib/resource-kind-order";
import { resourceMetricFor, type ResourceMetricIndex } from "@/lib/resource-metrics";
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
import { matchesResourceQuery, parseResourceQuery } from "./resourceQuery";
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

function sortText(row: ResourceSummary, column: ResourceSortColumn): string {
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
		case "age":
			return row.createdAt ?? row.age;
		default:
			return isPrinterSortColumn(column) ? (printerSortCell(row, column)?.text ?? "") : row.name;
	}
}

function metricValues(rows: ResourceSummary[], column: "cpu" | "memory", metrics?: ResourceMetricIndex): Float64Array {
	const values = new Float64Array(rows.length);
	for (let index = 0; index < rows.length; index++) {
		const metric = resourceMetricFor(metrics, rows[index], rows[index].metrics);
		values[index] = (column === "cpu" ? metric?.cpuMillicores : metric?.memoryBytes) ?? -1;
	}
	return values;
}

// Metric refreshes and sort changes sort the same rows array again. Ranking the
// names costs at least one collator call per name, so the ranks live as long as
// the array. Metric values are not kept, because they change under the same rows.
const retainedTextRanks = new WeakMap<readonly ResourceSummary[], Map<string, Ranks>>();

function textRanks(rows: ResourceSummary[], column: ResourceSortColumn | "nameTie"): Ranks {
	let retained = retainedTextRanks.get(rows);
	if (!retained) {
		retained = new Map();
		retainedTextRanks.set(rows, retained);
	}
	let ranks = retained.get(column);
	if (!ranks) {
		const values: string[] = [];
		for (const row of rows) values.push(column === "nameTie" ? row.name : sortText(row, column));
		ranks = column === "nameTie"
			? collationRanks(values, nameCollator.compare)
			: collationRanks(values, sortCollator.compare, numericGuess);
		retained.set(column, ranks);
	}
	return ranks;
}

function columnRanks(rows: ResourceSummary[], column: ResourceSortColumn, metrics?: ResourceMetricIndex): Ranks {
	if (column === "cpu" || column === "memory") return numberRanks(metricValues(rows, column, metrics));
	if (column === "restarts") return numberRanks(Float64Array.from(rows, (row) => row.restarts ?? -1));
	const declared = isPrinterSortColumn(column) ? printerSortNumbers(rows, column) : null;
	return declared ? numberRanks(declared) : textRanks(rows, column);
}

/** The sort a table of `rows` applies: by name while the chosen declared column has no header there. */
export function effectiveResourceSort(rows: ResourceSummary[], sort: ResourceSort): ResourceSort {
	if (!isPrinterSortColumn(sort.id)) return sort;
	const isShown = declaredTableColumns(rows).items.some((column) => printerSortColumn(column) === sort.id);
	return isShown ? sort : { id: "name", desc: false };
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
	const primary = columnRanks(rows, sort.id, metrics);
	// Each pass keeps the order of equal ranks, so the last tie rule goes first.
	let order = new Uint32Array(rows.length);
	for (let index = 0; index < order.length; index++) order[index] = index;
	if (contexts.length) {
		const contextRanks = new Map(contexts.map((context, index) => [context, index]));
		const ranks = new Uint32Array(rows.length);
		for (let index = 0; index < ranks.length; index++) ranks[index] = contextRanks.get(rows[index].cluster) ?? contexts.length;
		order = orderByRank(order, { ranks, count: contexts.length + 1 });
	}
	// Names with a rank each leave no name ties behind the name column.
	if (sort.id !== "name" || primary.merged) order = orderByRank(order, textRanks(rows, "nameTie"));
	order = orderByRank(order, primary, sort.desc);
	const sorted: ResourceSummary[] = [];
	for (const index of order) sorted.push(rows[index]);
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

/** `kindGroupRank`, looked up once per kind. */
function kindRanker(kindOrder: readonly string[]): (row: ResourceSummary) => number {
	const ranks = new Map<string, number>();
	return (row) => {
		let rank = ranks.get(row.kind);
		if (rank === undefined) {
			rank = kindGroupRank(row, kindOrder);
			ranks.set(row.kind, rank);
		}
		return rank;
	};
}

function gitOpsGroupedRows(
	rows: ResourceSummary[],
	kindOrder: readonly string[],
	multiContext: boolean,
	showKinds: boolean,
	preferredGitOpsResourceKeys?: ReadonlySet<string>,
): ResourceSummary[] {
	const preferredRows = new Set<ResourceSummary>();
	if (preferredGitOpsResourceKeys?.size) {
		for (const row of rows) {
			const key = argoResourceIdentityKey(row);
			if (key !== null && preferredGitOpsResourceKeys.has(key)) preferredRows.add(row);
		}
	}
	let ordered = rows;
	if (showKinds && preferredRows.size) {
		ordered = [];
		for (const row of rows) if (preferredRows.has(row)) ordered.push(row);
		for (const row of rows) if (!preferredRows.has(row)) ordered.push(row);
	}
	const groupFor = createGitOpsOwnershipGrouper(multiContext);
	const ownershipGroups = new Map<
		GitOpsOwnershipGroup,
		{ rank: number; rows: ResourceSummary[] }
	>();
	for (const row of ordered) {
		const owner = groupFor(row);
		const group = ownershipGroups.get(owner);
		if (group) {
			group.rows.push(row);
			if (!showKinds && preferredRows.has(row)) group.rank = -1;
		} else
			ownershipGroups.set(owner, {
				rank: preferredRows.has(row) ? -1 : owner.rank,
				rows: [row],
			});
	}
	const rankedOwnershipGroups = Array.from(ownershipGroups.values()).sort(
		(left, right) => left.rank - right.rank,
	);
	const rankForKind = kindRanker(kindOrder);
	const grouped: ResourceSummary[] = [];
	for (const { rank, rows: ownershipRows } of rankedOwnershipGroups) {
		if (!showKinds) {
			for (const row of ownershipRows) grouped.push(row);
			continue;
		}
		// Only a group led by a preferred row can contain preferred rows to lift.
		kindGroupedRows(
			ownershipRows,
			(row) => (rank === -1 && preferredRows.has(row) ? -1 : rankForKind(row)),
			grouped,
		);
	}
	return grouped;
}

function typeGroupedRows(
	rows: ResourceSummary[],
	kindOrder: readonly string[],
): ResourceSummary[] {
	const grouped: ResourceSummary[] = [];
	kindGroupedRows(rows, kindRanker(kindOrder), grouped);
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
	now = Date.now(),
): ResourceTableMembership {
	const query = parseResourceQuery(state.search);
	let searchedRows = query.error === null
		? filterResourceSearchIndex(projection.searchIndex, query.text, state.gitOpsFilter)
		: [];
	if (query.terms.length) searchedRows = searchedRows.filter((row) => matchesResourceQuery(row, query, now));
	// The Context filter narrows display only; every context is still read.
	const contextFilter = state.contextFilter;
	const scopedRows = contextFilter?.size
		? searchedRows.filter((row) => contextFilter.has(row.cluster))
		: searchedRows;
	const filteredRows = filterResourcesByHealth(scopedRows, state.healthFilter);
	const groupedByGitOps = filteredRows.some(hasGitOpsOwnership);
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
	let rowsByName: Map<string, ResourceSummary[]> | undefined;
	function rowForResource(resource: ResourceSummary) {
		if (!rowsByName) {
			rowsByName = new Map();
			for (const row of displayRows) {
				const named = rowsByName.get(row.name);
				if (named) named.push(row);
				else rowsByName.set(row.name, [row]);
			}
		}
		const key = resourceKey(resource);
		const looseKey = looseResourceKey(resource);
		let loose: ResourceSummary | undefined;
		let looseCount = 0;
		for (const row of rowsByName.get(resource.name) ?? []) {
			if (resourceKey(row) === key) return row;
			if (resource.apiVersion !== undefined && row.apiVersion !== undefined) continue;
			if (looseResourceKey(row) !== looseKey) continue;
			loose = row;
			looseCount++;
		}
		// Without an exact match, an unversioned identity counts only while it is unambiguous.
		return looseCount === 1 ? loose : undefined;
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
			gitOps: pageRows.some(hasGitOpsOwnership),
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
