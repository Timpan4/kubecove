import { untrack } from "svelte";
import { looseResourceKey } from "@/lib/resource-identity";
import type { ResourceScopeFailure } from "@/lib/resource-scope-types";
import type { ResourceSummary, ResourceTopology } from "@/lib/types";
import { buildResourceHealthSummary } from "./helpers";
import { hasGitOpsOwnership } from "@/lib/gitops-ownership-evidence";
import type { ResourceTableMembership } from "./resourceTableTypes";
import {
	branchMask,
	countTopologyGroups,
	GROUP_ABOVE,
	type GroupSelection,
	groupMatcher,
	topologyBranch,
	topologyGroupIndex,
	type TopologyGroups,
} from "./topology-groups";

interface GroupInputs {
	/** The graph as read, before any filter. */
	topology: ResourceTopology | undefined;
	context: string;
	scopedRows: ResourceSummary[];
	membership: ResourceTableMembership;
	failures: readonly ResourceScopeFailure[];
	selectedResource: ResourceSummary | null;
	/** Names the namespaces, context and mode. The table filter of a group ends when it changes. */
	scopeKey: string;
	/** The map shows the last observed state. */
	stale: boolean;
}

interface TableGroup extends GroupSelection {
	label: string;
	scopeKey: string;
}

/** What the map pane and its group list need. */
export interface MapGroups {
	readonly available: boolean;
	readonly grouped: boolean;
	readonly groups: TopologyGroups | null;
	readonly stale: boolean;
	/** Undefined while no namespace is open; null is the cluster-scoped group. */
	readonly openNamespace: string | null | undefined;
	readonly branch: string | null;
	toggle(): void;
	toggleNamespace(namespace: string | null): void;
	toggleBranch(id: string): void;
	openInTable(selection: GroupSelection, label: string): void;
}

/** Groups the ownership map by namespace and workload, and carries a group into the table. */
export function resourceBrowserGroups(inputs: () => GroupInputs, onOpenInTable: () => void) {
	// The user's choice for this browser. Without one, only large graphs open grouped.
	let choice = $state<boolean | null>(null);
	let openNamespace = $state<string | null | undefined>(undefined);
	let branchId = $state<string | null>(null);
	let stored = $state.raw<TableGroup | null>(null);

	const topology = $derived(inputs().topology);
	const available = $derived(Boolean(topology?.workloads?.length));
	const grouped = $derived(available && (choice ?? (topology?.nodes.length ?? 0) > GROUP_ABOVE));
	const tableGroup = $derived(stored?.scopeKey === inputs().scopeKey ? stored : null);
	const index = $derived(grouped || tableGroup ? topologyGroupIndex(topology) : null);
	const groups = $derived.by(() => {
		if (!grouped || !index) return null;
		const { context, scopedRows, membership, failures } = inputs();
		return countTopologyGroups(index, context, scopedRows, membership.filteredRows, failures);
	});
	const mask = $derived.by(() => {
		const id = branchId;
		if (!index || id === null) return null;
		const head = index.topology.nodes.findIndex((node) => node.id === id);
		return head < 0 ? null : branchMask(index, head);
	});
	const branch = $derived(groups && mask ? topologyBranch(groups, mask) : null);

	// The branch follows a resource opened in the table, once per resource, so the reader
	// can still look at another workload while its details stay open.
	let followed: string | null = null;
	$effect(() => {
		const { selectedResource } = inputs();
		if (!selectedResource) {
			followed = null;
			return;
		}
		const key = looseResourceKey(selectedResource);
		const node = grouped ? index?.positions.get(key) : undefined;
		if (!index || node === undefined || followed === key) return;
		followed = key;
		const head = index.topology.nodes[index.workloads[node]];
		if (!head || untrack(() => mask?.[node])) return;
		branchId = head.id;
		openNamespace = head.namespace ?? null;
	});

	const map: MapGroups = {
		get available() { return available; },
		get grouped() { return grouped; },
		get groups() { return groups; },
		get stale() { return inputs().stale; },
		get openNamespace() { return openNamespace; },
		get branch() { return mask ? branchId : null; },
		toggle() { choice = !grouped; },
		toggleNamespace(namespace) {
			openNamespace = openNamespace === namespace ? undefined : namespace;
			branchId = null;
		},
		toggleBranch(id) { branchId = branchId === id ? null : id; },
		openInTable(selection, label) {
			stored = { ...selection, label, scopeKey: inputs().scopeKey };
			onOpenInTable();
		},
	};

	return {
		map,
		get tableGroup() { return tableGroup; },
		clearTableGroup() { stored = null; },
		/** The graph and rows the map draws: the whole scope, or the open branch only. */
		get mapSource() {
			return grouped
				? { topology: branch?.topology, rows: branch?.rows ?? [] }
				: { topology, rows: inputs().membership.filteredRows };
		},
		/** `membership` narrowed to the opened group, after every other filter. */
		get tableMembership(): ResourceTableMembership {
			const { membership, context } = inputs();
			if (!tableGroup) return membership;
			// The graph is being read again, so which rows belong to the group is unknown.
			const keep = index ? groupMatcher(index, context, tableGroup) : () => false;
			const scopedRows = membership.scopedRows.filter(keep);
			const filteredRows = membership.filteredRows.filter(keep);
			return { ...membership, scopedRows, filteredRows, groupedByGitOps: filteredRows.some(hasGitOpsOwnership), healthSummary: buildResourceHealthSummary(scopedRows) };
		},
	};
}
