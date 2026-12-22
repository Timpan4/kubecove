import type { StatusTone } from "@/components/status-badge-styles";
import {
	gitOpsOwnershipFilterKeys,
	gitOpsOwnershipFilterValue,
	gitOpsOwnershipGroupLabel,
	presentedOwner,
} from "@/lib/gitops-ownership-evidence";
import { kindLabel } from "@/lib/kind-identity";
import { classifyResourceHealth } from "@/lib/resource-health";
import { isNumber } from "@/lib/type-guards";
import type {
	ArgoApplicationSummary,
	GitOpsOwnerSummary,
	ResourceKindSelection,
	ResourceSummary,
	WatchResourceKey,
} from "@/lib/types";
import type { ResourceSortingState } from "./table-state";

export interface HealthSummary {
	total: number;
	healthy: number;
	attention: number;
	degraded: number;
	unknown: number;
	notEvaluated: number;
	restartEvidence: number;
}

export type HealthFilter =
	| "all"
	| "healthy"
	| "attention"
	| "degraded"
	| "unknown"
	| "notEvaluated"
	| "restarted";

export interface ScopePill {
	kind: "namespaces" | "kinds" | "argoApp" | "gitOpsOwner";
	label: string;
	value: string;
}

export interface ResourceSearchEntry {
	resource: ResourceSummary;
	searchText: string;
	gitOpsFilterKeys: string[];
}
const SUCCESS_STATUS_VALUES = new Set([
	"running",
	"succeeded",
	"complete",
	"completed",
	"ready",
]);
const FAILURE_STATUS_VALUES = new Set([
	"failed",
	"error",
	"crashloopbackoff",
	"imagepullbackoff",
]);
const WARNING_STATUS_VALUES = new Set(["pending", "terminating", "unknown"]);

function normalized(value: string | undefined): string {
	return value?.trim().toLowerCase() ?? "";
}

export function resourceStatusTone(value: string | undefined): StatusTone {
	const status = normalized(value);
	if (SUCCESS_STATUS_VALUES.has(status)) return "success";
	if (FAILURE_STATUS_VALUES.has(status)) return "error";
	if (WARNING_STATUS_VALUES.has(status)) return "warning";
	return "neutral";
}

function isSuccessfulTerminalPod(
	row: Pick<ResourceSummary, "kind" | "status">,
): boolean {
	return (
		row.kind === "Pod" &&
		["succeeded", "complete", "completed"].includes(normalized(row.status))
	);
}

export function resourceReadyChip(
	row: Pick<ResourceSummary, "kind" | "status" | "ready">,
): { value: string; tone: StatusTone } | null {
	const ready = normalized(row.ready);
	if (ready === "true") return { value: "Ready", tone: "success" };
	if (ready === "false") {
		return isSuccessfulTerminalPod(row)
			? { value: "Completed", tone: "success" }
			: { value: "Not ready", tone: "error" };
	}
	return null;
}

export function argoApplicationResourceNamespaces(
	app: Pick<ArgoApplicationSummary, "destinationNamespace" | "resourceNamespaces">,
): string[] {
	const namespaces = Array.from(
		new Set(app.resourceNamespaces.map((namespace) => namespace.trim()).filter(Boolean)),
	).sort((a, b) => a.localeCompare(b));
	if (namespaces.length > 0) return namespaces;
	const destination = app.destinationNamespace?.trim();
	return destination ? [destination] : [];
}

const TOPOLOGY_WATCH_KINDS = [
	"Deployment",
	"DaemonSet",
	"ReplicaSet",
	"StatefulSet",
	"CronJob",
	"Job",
	"Pod",
	"PersistentVolumeClaim",
	"Service",
	"EndpointSlice",
	"Ingress",
	"ConfigMap",
	"Secret",
] as const;

export function topologyWatchKeys(namespaces: string[]): WatchResourceKey[] {
	const namespaceScopes: Array<string | undefined> =
		namespaces.length === 0 ? [undefined] : namespaces;
	return TOPOLOGY_WATCH_KINDS.flatMap((kind) =>
		namespaceScopes.map((namespace) => ({
			resourceKind: { kind },
			namespace,
		})),
	);
}

export function sortedRows(
	data: ResourceSummary[],
	sorting: ResourceSortingState,
): ResourceSummary[] {
	if (sorting.length === 0) return data;
	return [...data].sort((a, b) => {
		for (const { id, desc } of sorting) {
			const av = resourceSortValue(a, id);
			const bv = resourceSortValue(b, id);
			if (av == null && bv == null) continue;
			if (av == null) return desc ? 1 : -1;
			if (bv == null) return desc ? -1 : 1;
			const cmp =
				isNumber(av) && isNumber(bv)
					? av - bv
					: String(av).localeCompare(String(bv), undefined, {
							numeric: true,
							sensitivity: "base",
						});
			if (cmp !== 0) return desc ? -cmp : cmp;
		}
		return 0;
	});
}

function resourceSortValue(resource: ResourceSummary, id: string): string | number | undefined {
	const value = Object.entries(resource).find(([key]) => key === id)?.[1];
	return isNumber(value) ? value : value === undefined || value === null ? undefined : String(value);
}

export function filterResources(
	data: ResourceSummary[],
	search: string,
	argoAppFilter: string,
): ResourceSummary[] {
	return filterResourceSearchIndex(
		buildResourceSearchIndex(data),
		search,
		argoAppFilter,
	);
}

// One cache per mode: the same rows can show in a one-context and a multi-context workspace.
const searchEntries = new WeakMap<ResourceSummary, ResourceSearchEntry>();
const multiContextEntries = new WeakMap<ResourceSummary, ResourceSearchEntry>();

function searchTextFor(resource: ResourceSummary, owner: GitOpsOwnerSummary | undefined, multiContext: boolean): string {
	const terms: string[] = [];
	const add = (value: string | null | undefined) => {
		if (value) terms.push(value);
	};
	add(resource.name);
	add(resource.namespace);
	add(resource.kind);
	add(resource.apiVersion);
	add(resource.group);
	add(resource.plural);
	add(resource.ownerRef);
	add(resource.helmRelease);
	if (owner) {
		add(owner.provider);
		add(owner.kind);
		add(owner.name);
		add(owner.namespace);
		add(owner.confidence);
		add(owner.provenance);
	}
	if (multiContext) add(resource.cluster);
	// Every search scans this text. `join` makes one flat string, which scans faster than a concatenation.
	return terms.join("\n").toLowerCase();
}

/**
 * `multiContext`, for workspaces with more than one context, adds each row's
 * context name last to its search text and keys its owner filter by context.
 */
export function buildResourceSearchIndex(
	data: ResourceSummary[],
	multiContext = false,
): ResourceSearchEntry[] {
	const entries: ResourceSearchEntry[] = [];
	const cache = multiContext ? multiContextEntries : searchEntries;
	for (const resource of data) {
		const cached = cache.get(resource);
		if (cached) { entries.push(cached); continue; }
		const owner = presentedOwner(resource);
		const entry = {
			resource,
			gitOpsFilterKeys: owner
				? gitOpsOwnershipFilterKeys(resource, owner, multiContext)
				: [],
			searchText: searchTextFor(resource, owner, multiContext),
		};
		cache.set(resource, entry);
		entries.push(entry);
	}
	return entries;
}

export function filterResourceSearchIndex(
	index: ResourceSearchEntry[],
	search: string,
	argoAppFilter: string,
	limit = Infinity,
): ResourceSummary[] {
	const term = search.trim().toLowerCase();
	const rows: ResourceSummary[] = [];
	for (const entry of index) {
		if (rows.length >= limit) break;
		if (argoAppFilter && !entry.gitOpsFilterKeys.includes(argoAppFilter)) {
			continue;
		}
		if (!term || entry.searchText.includes(term)) {
			rows.push(entry.resource);
		}
	}
	return rows;
}

export function formatResourceTypeGroupLabel(resource: ResourceSummary): string {
	const plural = resource.plural?.trim();
	if (plural) {
		const kindLower = resource.kind.toLowerCase();
		const pluralLower = plural.toLowerCase();
		let sharedPrefix = 0;
		while (
			sharedPrefix < kindLower.length &&
			sharedPrefix < pluralLower.length &&
			kindLower[sharedPrefix] === pluralLower[sharedPrefix]
		) {
			sharedPrefix += 1;
		}
		return sharedPrefix > 0
			? `${resource.kind.slice(0, sharedPrefix)}${plural.slice(sharedPrefix)}`
			: `${plural[0]?.toUpperCase() ?? ""}${plural.slice(1)}`;
	}
	if (/[^aeiou]y$/i.test(resource.kind)) return `${resource.kind.slice(0, -1)}ies`;
	if (/(s|x|z|ch|sh)$/i.test(resource.kind)) return `${resource.kind}es`;
	return `${resource.kind}s`;
}

export function resourceGroupCollapseKey(
	resource: ResourceSummary,
	multiContext = false,
): string {
	return ownershipGroupKey(gitOpsOwnershipGroupLabel(resource, multiContext));
}

/**
 * Without GitOps grouping one kind group row spans every Helm release and
 * ownership group, so its key uses one empty group for all rows.
 */
export function resourceTypeGroupCollapseKey(
	resource: ResourceSummary,
	groupedByGitOps: boolean,
	multiContext = false,
): string {
	const group = groupedByGitOps
		? gitOpsOwnershipGroupLabel(resource, multiContext)
		: "";
	return typeGroupKey(group, formatResourceTypeGroupLabel(resource));
}

export function ownershipGroupKey(groupLabel: string): string {
	return `group:${groupLabel}`;
}

export function typeGroupKey(groupLabel: string, typeLabel: string): string {
	return `group:${groupLabel}::type:${typeLabel}`;
}

export function describeResourceScope(
	namespaces: string[],
	kinds: ResourceKindSelection[],
	argoAppFilter: string,
): ScopePill[] {
	const pills: ScopePill[] = [];
	pills.push({
		kind: "namespaces",
		label: namespaces.length === 1 ? "Namespace" : "Namespaces",
		value:
			namespaces.length === 0
				? "All namespaces"
				: namespaces.length <= 2
					? namespaces.join(", ")
					: `${namespaces.slice(0, 2).join(", ")} +${namespaces.length - 2}`,
	});
	if (kinds.length > 0) {
		pills.push({
			kind: "kinds",
			label: kinds.length === 1 ? "Kind" : "Kinds",
			value:
				kinds.length <= 3
					? kinds.map(kindLabel).join(", ")
					: `${kinds.slice(0, 3).map(kindLabel).join(", ")} +${
							kinds.length - 3
						}`,
		});
	}
	if (argoAppFilter) {
		pills.push({
			kind: "gitOpsOwner",
			label: "GitOps",
			value: gitOpsOwnershipFilterValue(argoAppFilter),
		});
	}
	return pills;
}

export function filterResourcesByHealth(
	rows: ResourceSummary[],
	filter: HealthFilter,
): ResourceSummary[] {
	if (filter === "all") return rows;
	const filtered: ResourceSummary[] = [];
	for (const row of rows) if (classifyResourceHealth(row)[filter]) filtered.push(row);
	return filtered;
}

export function buildResourceHealthSummary(
	rows: ResourceSummary[],
): HealthSummary {
	const summary: HealthSummary = {
		total: rows.length,
		healthy: 0,
		attention: 0,
		degraded: 0,
		unknown: 0,
		notEvaluated: 0,
		restartEvidence: 0,
	};
	for (const row of rows) {
		const flags = classifyResourceHealth(row);
		if (flags.healthy) summary.healthy++;
		if (flags.attention) summary.attention++;
		if (flags.degraded) summary.degraded++;
		if (flags.unknown) summary.unknown++;
		if (flags.notEvaluated) summary.notEvaluated++;
		if (flags.restarted) summary.restartEvidence++;
	}
	return summary;
}
