import type { ResourceScopeFailure } from "@/lib/resource-scope-types";
import { looseResourceKey } from "@/lib/resource-identity";
import type { ResourceSummary, ResourceTopology } from "@/lib/types";

/** Maps above this many nodes open grouped; smaller ones draw whole. Same as GPUI's `GROUP_ABOVE`. */
export const GROUP_ABOVE = 500;
/** The workload of everything that no workload heads. */
export const OTHER = -1;

/** The groups of one ownership graph, whichever rows are visible. Nodes are positions in `topology.nodes`. */
export interface TopologyGroupIndex {
	topology: ResourceTopology;
	workloads: readonly number[];
	/** The node of each row, by loose key. */
	positions: ReadonlyMap<string, number>;
}

export interface NamespaceGroup {
	/** Null holds the cluster-scoped resources. */
	namespace: string | null;
	/** Rows the table shows for it. */
	objects: number;
	/** Rows that were read and that the filters leave out. */
	hidden: number;
	/** Kinds this account may not list here. Their objects cannot be counted. */
	denied: number;
	/** Kinds whose list failed for another reason. */
	unavailable: number;
}

export interface WorkloadGroup {
	/** The heading node's position, or `OTHER`. */
	head: number;
	kind: string | null;
	name: string;
	objects: number;
	hidden: number;
}

export interface TopologyGroups {
	index: TopologyGroupIndex;
	namespaces: NamespaceGroup[];
	/** Rows shown and hidden per heading node. */
	objects: Uint32Array;
	hidden: Uint32Array;
	/** The filtered rows of the map's context and the node of each, or -1. */
	rows: ResourceSummary[];
	rowNodes: Int32Array;
	totalObjects: number;
	totalHidden: number;
	/** Kinds that no namespace of the scope could list. */
	denied: number;
}

/** One group, as the table filter keeps it. `workload` is a node id, `OTHER_WORKLOAD`, or null for the whole namespace. */
export interface GroupSelection {
	namespace: string | null;
	workload: string | null;
}
export const OTHER_WORKLOAD = "other";

export function topologyGroupIndex(topology: ResourceTopology | undefined): TopologyGroupIndex | null {
	const workloads = topology?.workloads;
	if (!topology || !workloads?.length || workloads.length !== topology.nodes.length) return null;
	const positions = new Map<string, number>();
	for (let node = 0; node < topology.nodes.length; node++) positions.set(looseResourceKey(topology.nodes[node].summary), node);
	return { topology, workloads, positions };
}

/** The heading node of a row's workload, or `OTHER`. A row the graph does not know belongs to no workload. */
export function rowHead(index: TopologyGroupIndex, row: ResourceSummary): number {
	const node = index.positions.get(looseResourceKey(row));
	return node === undefined ? OTHER : index.workloads[node];
}

/**
 * Counts `scoped`, every row read, and `filtered`, the rows the table shows, into the
 * groups of `context`. Each row is counted once, so the groups add up to the table.
 */
export function countTopologyGroups(
	index: TopologyGroupIndex,
	context: string,
	scoped: readonly ResourceSummary[],
	filtered: readonly ResourceSummary[],
	failures: readonly ResourceScopeFailure[],
): TopologyGroups {
	const objects = new Uint32Array(index.workloads.length);
	const all = new Uint32Array(index.workloads.length);
	const namespaces = new Map<string | null, NamespaceGroup>();
	const groupOf = (namespace: string | null) => {
		const known = namespaces.get(namespace);
		if (known) return known;
		const group: NamespaceGroup = { namespace, objects: 0, hidden: 0, denied: 0, unavailable: 0 };
		namespaces.set(namespace, group);
		return group;
	};

	let total = 0;
	for (const row of scoped) {
		if (row.cluster !== context) continue;
		const head = rowHead(index, row);
		if (head !== OTHER) all[head]++;
		// Every scoped row counts as hidden until the filtered pass takes it back.
		groupOf(row.namespace ?? null).hidden++;
		total++;
	}
	const rows: ResourceSummary[] = [];
	const nodes: number[] = [];
	for (const row of filtered) {
		if (row.cluster !== context) continue;
		const node = index.positions.get(looseResourceKey(row)) ?? -1;
		const head = node < 0 ? OTHER : index.workloads[node];
		if (head !== OTHER) objects[head]++;
		const group = groupOf(row.namespace ?? null);
		group.objects++;
		group.hidden--;
		rows.push(row);
		nodes.push(node);
	}

	let denied = 0;
	for (const failure of failures) {
		if (failure.clusterContext !== context) continue;
		const isDenied = failure.error.kind === "forbidden";
		const namespace = failure.request.namespace;
		if (namespace) groupOf(namespace)[isDenied ? "denied" : "unavailable"]++;
		else if (isDenied) denied++;
	}

	return {
		index, objects, rows, denied,
		hidden: all.map((count, head) => count - objects[head]),
		namespaces: Array.from(namespaces.values()).sort((left, right) => compareNamespaces(left.namespace, right.namespace)),
		rowNodes: Int32Array.from(nodes),
		totalObjects: rows.length,
		totalHidden: total - rows.length,
	};
}

/** The workloads of one namespace that show at least one row, by name, then everything outside them. */
export function namespaceWorkloads(groups: TopologyGroups, namespace: string | null): WorkloadGroup[] {
	const { nodes } = groups.index.topology;
	const group = groups.namespaces.find((item) => item.namespace === namespace);
	if (!group) return [];
	const workloads: WorkloadGroup[] = [];
	let objects = 0;
	let hidden = 0;
	for (let head = 0; head < nodes.length; head++) {
		if (!groups.objects[head] && !groups.hidden[head]) continue;
		const node = nodes[head];
		if ((node.namespace ?? null) !== namespace) continue;
		objects += groups.objects[head];
		hidden += groups.hidden[head];
		if (groups.objects[head]) workloads.push({ head, kind: node.kind, name: node.name, objects: groups.objects[head], hidden: groups.hidden[head] });
	}
	workloads.sort((left, right) => compareText(left.name, right.name) || compareText(left.kind ?? "", right.kind ?? ""));
	if (group.objects > objects) workloads.push({ head: OTHER, kind: null, name: "Other resources", objects: group.objects - objects, hidden: group.hidden - hidden });
	return workloads;
}

/** The nodes of one workload and what they use directly, such as a shared ConfigMap. */
export function branchMask({ topology, workloads }: TopologyGroupIndex, head: number): Uint8Array {
	const mask = new Uint8Array(workloads.length);
	const used = new Set<string>();
	for (let node = 0; node < mask.length; node++) {
		if (workloads[node] !== head) continue;
		mask[node] = 1;
		for (const reference of topology.nodes[node].references ?? []) used.add(reference.target);
	}
	if (used.size) for (let node = 0; node < mask.length; node++) if (used.has(topology.nodes[node].id)) mask[node] = 1;
	return mask;
}

/** The part of the graph and of the table rows that one workload draws. */
export function topologyBranch(groups: TopologyGroups, mask: Uint8Array) {
	const { topology } = groups.index;
	const nodes = topology.nodes.filter((_, node) => mask[node]);
	const ids = new Set(nodes.map((node) => node.id));
	return {
		topology: {
			nodes,
			edges: topology.edges.filter((edge) => ids.has(edge.source) && ids.has(edge.target)),
			warnings: topology.warnings,
		},
		rows: groups.rows.filter((_, row) => groups.rowNodes[row] >= 0 && mask[groups.rowNodes[row]]),
	};
}

/** Whether the table filter of one group keeps `row`. */
export function groupMatcher(index: TopologyGroupIndex, context: string, selection: GroupSelection): (row: ResourceSummary) => boolean {
	const { namespace, workload } = selection;
	const head = workload === null || workload === OTHER_WORKLOAD ? OTHER : index.topology.nodes.findIndex((node) => node.id === workload);
	return (row) => {
		if (row.cluster !== context || (row.namespace ?? null) !== namespace) return false;
		if (workload === null) return true;
		// A workload that is gone matches nothing, rather than everything outside workloads.
		return (workload === OTHER_WORKLOAD || head >= 0) && rowHead(index, row) === head;
	};
}

export function namespaceLabel(namespace: string | null): string {
	return namespace ?? "Cluster scoped";
}

/** Every state of a group in words, with the counts that are zero left out. */
export function groupNotes(group: { objects: number; hidden: number; denied?: number; unavailable?: number }, isStale: boolean): string[] {
	const kinds = (count: number) => `${count} ${count === 1 ? "kind" : "kinds"}`;
	const notes: string[] = [];
	if (group.hidden) notes.push(`${group.hidden} hidden`);
	if (group.denied) notes.push(`${kinds(group.denied)} denied`);
	if (group.unavailable) notes.push(`${kinds(group.unavailable)} unavailable`);
	if (isStale && group.objects) notes.push(`${group.objects} stale`);
	return notes;
}

/** Cluster-scoped resources come last. */
function compareNamespaces(left: string | null, right: string | null): number {
	if (left === null || right === null) return Number(left === null) - Number(right === null);
	return compareText(left, right);
}

/** By code point, which GPUI's `str` order matches. */
function compareText(left: string, right: string): number {
	return left < right ? -1 : left > right ? 1 : 0;
}
