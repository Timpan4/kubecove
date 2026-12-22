import type { HealthFilter } from "@/features/resources";
import { buildWorkspaceFetchKeys, buildWorkspaceFetchPlans } from "@/features/workspaces";
import { createGitOpsOwnershipGrouper, type GitOpsOwnershipGroup, gitOpsOwnershipGroupLabel } from "@/lib/gitops-ownership-evidence";
import { queryKeys } from "@/lib/queryKeys";
import { resourceKey } from "@/lib/resource-identity";
import type {
	IncidentCockpitItem,
	IncidentSeverity,
	ResourceSummary,
} from "@/lib/types";
import {
	type SavedWorkspace,
	workspaceScopeContexts,
} from "@/lib/workspace-model";

export type IncidentFilter = "all" | IncidentSeverity;

export interface IncidentCounts {
	total: number;
	degraded: number;
	attention: number;
	restarted: number;
	warning: number;
}

const SEVERITY_WEIGHT = {
	degraded: 4,
	attention: 3,
	restarted: 2,
	warning: 1,
} satisfies Record<IncidentSeverity, number>;

const STATE_WEIGHT = {
	active: 3,
	resolved: 2,
	historical: 1,
} as const;

export function incidentState(item: IncidentCockpitItem) {
	return item.state ?? (item.severity === "restarted" ? "historical" : "active");
}

function latestSignalTime(item: IncidentCockpitItem): number {
	const value = item.latestSignalAt ?? item.latestWarningEvent?.lastSeenAt;
	if (!value) return 0;
	const time = new Date(value).getTime();
	return Number.isNaN(time) ? 0 : time;
}

export function incidentGroupLabel(resource: ResourceSummary): string {
	return gitOpsOwnershipGroupLabel(resource);
}

export function filterIncidentItems(
	items: IncidentCockpitItem[],
	filter: IncidentFilter,
): IncidentCockpitItem[] {
	if (filter === "all") return items;
	return items.filter((item) => incidentMatchesFilter(item, filter));
}

function incidentMatchesFilter(
	item: IncidentCockpitItem,
	filter: Exclude<IncidentFilter, "all">,
): boolean {
	if (filter === "restarted") {
		return item.severity === "restarted" ||
			item.signals.some((signal) => signal.kind === "restart") ||
			item.resource.healthAssessment?.evidence.some(
				(evidence) => evidence.source === "containerRestart",
			) === true;
	}
	if (filter === "warning") {
		return item.severity === "warning" ||
			item.warningEventCount > 0 ||
			item.signals.some((signal) => signal.kind === "event") ||
			item.resource.healthAssessment?.evidence.some(
				(evidence) => evidence.source === "warningEvent",
			) === true;
	}
	return item.severity === filter;
}

export function countIncidentItems(
	items: IncidentCockpitItem[],
): IncidentCounts {
	const counts: IncidentCounts = {
		total: 0,
		degraded: 0,
		attention: 0,
		restarted: 0,
		warning: 0,
	};
	for (const item of items) {
		counts.total += 1;
		if (item.severity === "degraded") counts.degraded += 1;
		if (item.severity === "attention") counts.attention += 1;
		if (incidentMatchesFilter(item, "restarted")) counts.restarted += 1;
		if (incidentMatchesFilter(item, "warning")) counts.warning += 1;
	}
	return counts;
}

export function sortIncidentItems(
	items: IncidentCockpitItem[],
): IncidentCockpitItem[] {
	// Weights and signal times are computed once per item, not on every
	// comparison; parsing the signal date dominated the sort.
	const keyed = items.map((item) => ({
		item,
		state: STATE_WEIGHT[incidentState(item)],
		severity: SEVERITY_WEIGHT[item.severity],
		time: latestSignalTime(item),
	}));
	keyed.sort((a, b) => {
		const stateDelta = b.state - a.state;
		if (stateDelta !== 0) return stateDelta;
		const severityDelta = b.severity - a.severity;
		if (severityDelta !== 0) return severityDelta;
		const recencyDelta = b.time - a.time;
		if (recencyDelta !== 0) return recencyDelta;
		const namespaceDelta = (a.item.resource.namespace ?? "").localeCompare(
			b.item.resource.namespace ?? "",
		);
		if (namespaceDelta !== 0) return namespaceDelta;
		const kindDelta = a.item.resource.kind.localeCompare(b.item.resource.kind);
		if (kindDelta !== 0) return kindDelta;
		return a.item.resource.name.localeCompare(b.item.resource.name);
	});
	const sorted: IncidentCockpitItem[] = [];
	for (const entry of keyed) sorted.push(entry.item);
	return sorted;
}

// Filter and selection changes show the same incidents again. The sort is stable,
// so filtering a sorted list gives the same order as sorting a filtered one.
const sortedByItems = new WeakMap<readonly IncidentCockpitItem[], IncidentCockpitItem[]>();

function retainedSortedItems(items: IncidentCockpitItem[]): IncidentCockpitItem[] {
	let sorted = sortedByItems.get(items);
	if (!sorted) {
		sorted = sortIncidentItems(items);
		sortedByItems.set(items, sorted);
	}
	return sorted;
}

export function groupIncidentItems(
	items: IncidentCockpitItem[],
): Array<{ label: string; items: IncidentCockpitItem[] }> {
	return groupSortedIncidentItems(sortIncidentItems(items));
}

function groupSortedIncidentItems(
	items: IncidentCockpitItem[],
): Array<{ label: string; items: IncidentCockpitItem[] }> {
	const groupFor = createGitOpsOwnershipGrouper(false);
	const groups = new Map<GitOpsOwnershipGroup, IncidentCockpitItem[]>();
	for (const item of items) {
		const owner = groupFor(item.resource);
		const group = groups.get(owner);
		if (group) group.push(item);
		else groups.set(owner, [item]);
	}
	return Array.from(groups, ([{ label }, groupItems]) => ({
		label,
		items: groupItems,
	}));
}

export function buildIncidentQueryState(
	workspace: SavedWorkspace,
	sourceReady: boolean,
	kubeconfigSourceKey?: string,
) {
	const fetchKeys = buildWorkspaceFetchKeys(workspace.scope);
	return {
		queryKey: queryKeys.incidentCockpit(
			workspaceScopeContexts(workspace.scope).join("|"),
			fetchKeys,
			kubeconfigSourceKey,
		),
		fetchPlans: buildWorkspaceFetchPlans(workspace.scope),
		enabled: sourceReady && fetchKeys.length > 0,
	};
}

export function buildIncidentSurfaceState(
	items: IncidentCockpitItem[],
	filter: IncidentFilter,
	selectedKey?: string | null,
) {
	const counts = countIncidentItems(items);
	const visibleItems = filterIncidentItems(retainedSortedItems(items), filter);
	const groups = groupSortedIncidentItems(visibleItems);
	const selectedIncident = selectedKey
		? visibleItems.find((item) => incidentItemKey(item) === selectedKey) ?? visibleItems[0] ?? null
		: visibleItems[0] ?? null;
	const resolvedSelectedKey = selectedIncident ? incidentItemKey(selectedIncident) : null;
	return {
		counts,
		filterOptions: buildIncidentFilterOptions(counts),
		groups,
		visibleItems,
		visibleCount: visibleItems.length,
		selectedKey: resolvedSelectedKey,
		selectedIncident,
		emptyState:
			counts.total === 0 ? "clean" : groups.length === 0 ? "filtered" : "ready",
	} as const;
}

export function reconcileIncidentSelection(
	items: IncidentCockpitItem[],
	selectedKey: string | null | undefined,
): string | null {
	if (selectedKey && items.some((item) => incidentItemKey(item) === selectedKey)) {
		return selectedKey;
	}
	const first = sortIncidentItems(items)[0];
	return first ? incidentItemKey(first) : null;
}

export interface IncidentFilterOption {
	id: IncidentFilter;
	label: string;
	count: number;
}

export function buildIncidentFilterOptions(
	counts: IncidentCounts,
): IncidentFilterOption[] {
	return [
		{ id: "all", label: "All", count: counts.total },
		{ id: "degraded", label: "Degraded", count: counts.degraded },
		{ id: "attention", label: "Needs attention", count: counts.attention },
		{ id: "restarted", label: "Restart evidence", count: counts.restarted },
		{ id: "warning", label: "Warnings", count: counts.warning },
	];
}

export function incidentResourcesHealthFilter(
	filter: IncidentFilter,
): HealthFilter {
	return filter === "degraded" ||
		filter === "attention" ||
		filter === "restarted"
		? filter
		: "all";
}

export function incidentSeverityLabel(item: IncidentCockpitItem): string {
	if (item.severity === "degraded") return "Degraded";
	if (item.severity === "attention") return "Needs attention";
	if (item.severity === "restarted") {
		if (incidentState(item) === "historical") return "Historical restart";
		if (incidentState(item) === "resolved") return "Resolved restart";
		return "Active restart";
	}
	return "Warning";
}

export function incidentScopeLabel(item: IncidentCockpitItem): string {
	const namespace = item.resource.namespace ?? "cluster";
	return `${namespace} / ${item.resource.cluster}`;
}

export function incidentSignalSummary(item: IncidentCockpitItem): string {
	const visible = item.signals.slice(0, 3);
	if (visible.length === 0) {
		return item.latestWarningEvent?.message ?? "-";
	}
	const summary = visible
		.map((signal) =>
			signal.message ? `${signal.label}: ${signal.message}` : signal.label,
		)
		.join(" | ");
	const hiddenCount = item.signals.length - visible.length;
	return hiddenCount > 0 ? `${summary} | +${hiddenCount} more` : summary;
}

export function incidentItemKey(item: IncidentCockpitItem): string {
	return resourceKey(item.resource);
}

export function incidentCaseTitle(item: IncidentCockpitItem): string {
	const resource = `${item.resource.kind}/${item.resource.name}`;
	const signal = item.signals[0]?.label ?? item.latestWarningEvent?.reason ?? incidentSeverityLabel(item);
	return `${resource}: ${signal}`;
}

export function incidentCaseSummary(item: IncidentCockpitItem): string {
	const signal = item.signals[0];
	if (signal?.message) return signal.message;
	if (item.latestWarningEvent?.message) return item.latestWarningEvent.message;
	return `${incidentSeverityLabel(item)} signal in ${incidentScopeLabel(item)}.`;
}
