import type { Section } from "./topology-sections";
import type { SmoothStepPathOptions } from "@xyflow/system";
import { orderByRank } from "@/lib/collation-ranks";
import type { TopologyGraph } from "./topology-graph";

export const NODE_WIDTH = 190;
export const NODE_HEIGHT = 78;
export const SUPPORT_WIDTH = 340;
export const SUPPORT_HEIGHT = 50;
const COLUMN_GAP = 104;
const ROW_GAP = 14;
export const CANVAS_PADDING = 96;
const SUBTREE_GAP = 20;
const ROOT_GROUP_GAP = 16;
const STANDALONE_GROUP_GAP = 10;

export interface TopologyLayoutMetrics {
	nodeWidth: number;
	nodeHeight: number;
	columnGap: number;
	rowGap: number;
}

export const DEFAULT_TOPOLOGY_LAYOUT: TopologyLayoutMetrics = {
	nodeWidth: NODE_WIDTH,
	nodeHeight: NODE_HEIGHT,
	columnGap: COLUMN_GAP,
	rowGap: ROW_GAP,
};

export const EDGE_PATH_OPTIONS: SmoothStepPathOptions = {
	borderRadius: 10,
	offset: 22,
	stepPosition: 0.42,
};

interface KindRanks {
	[kind: string]: number;
}

const KIND_RANK: KindRanks = {
	Deployment: 0,
	DaemonSet: 0,
	StatefulSet: 0,
	CronJob: 0,
	Service: 0,
	Ingress: 0,
	ConfigMap: 0,
	Secret: 0,
	ReplicaSet: 1,
	Job: 1,
	EndpointSlice: 2,
	Pod: 2,
	PersistentVolumeClaim: 3,
};

export function kindRank(kind: string): number {
	return KIND_RANK[kind] ?? 9;
}

/**
 * The graph by node index, so the layout passes read arrays instead of looking
 * every node ID up again. Indexes are places in `graph.nodes`.
 */
export interface IndexedTopology {
	graph: TopologyGraph;
	indexById: Map<string, number>;
	/** `parents` from `parentStarts[index]` to `parentStarts[index + 1]` are a node's parents in edge order. */
	parentStarts: Uint32Array;
	parents: Uint32Array;
	hasChildren: Uint8Array;
	kindRanks: Uint8Array;
	/** Creation time in milliseconds, or NaN without a valid one. */
	createdAt: Float64Array;
}

export function indexTopology(graph: TopologyGraph): IndexedTopology {
	const { nodes, edges } = graph;
	const indexById = new Map<string, number>();
	const kindRanks = new Uint8Array(nodes.length);
	const createdAt = new Float64Array(nodes.length);
	for (let index = 0; index < nodes.length; index++) {
		const { id, kind, summary } = nodes[index];
		indexById.set(id, index);
		kindRanks[index] = kindRank(kind);
		createdAt[index] = summary.createdAt ? Date.parse(summary.createdAt) : Number.NaN;
	}
	const sources = new Uint32Array(edges.length);
	const targets = new Uint32Array(edges.length);
	const parentStarts = new Uint32Array(nodes.length + 1);
	const hasChildren = new Uint8Array(nodes.length);
	for (let edge = 0; edge < edges.length; edge++) {
		sources[edge] = indexById.get(edges[edge].source) ?? 0;
		targets[edge] = indexById.get(edges[edge].target) ?? 0;
		hasChildren[sources[edge]] = 1;
		parentStarts[targets[edge] + 1]++;
	}
	for (let index = 0; index < nodes.length; index++) parentStarts[index + 1] += parentStarts[index];
	const next = parentStarts.slice();
	const parents = new Uint32Array(edges.length);
	for (let edge = 0; edge < edges.length; edge++) parents[next[targets[edge]]++] = sources[edge];
	return { graph, indexById, parentStarts, parents, hasChildren, kindRanks, createdAt };
}

const hasParents = ({ parentStarts }: IndexedTopology, index: number) => parentStarts[index + 1] > parentStarts[index];

function createdAtNewestFirstKey(ms: number): string {
	if (Number.isNaN(ms)) return "1:";
	return `0:${String(Number.MAX_SAFE_INTEGER - ms).padStart(16, "0")}`;
}

// `localeCompare` with an options argument builds a new ICU collator on every
// call. ECMA-402 defines it as `new Intl.Collator(locales, options).compare`,
// so one shared collator keeps the order and skips that cost per comparison.
const NAME_COLLATOR = new Intl.Collator(undefined, { numeric: true });

function compareTopologyNodes({ graph, kindRanks, createdAt }: IndexedTopology, left: number, right: number): number {
	const rank = kindRanks[left] - kindRanks[right];
	if (rank !== 0) return rank;
	const a = graph.nodes[left];
	const b = graph.nodes[right];
	const namespace = (a.namespace ?? "").localeCompare(b.namespace ?? "");
	if (namespace !== 0) return namespace;
	const kind = a.kind.localeCompare(b.kind);
	if (kind !== 0) return kind;
	// Newest first; nodes without a creation time go last.
	const undated = Number(Number.isNaN(createdAt[left])) - Number(Number.isNaN(createdAt[right]));
	const age = undated || createdAt[right] - createdAt[left];
	return age || NAME_COLLATOR.compare(a.name, b.name);
}

export function topologyColumnDepth({ graph, parentStarts, parents, kindRanks }: IndexedTopology): Int32Array {
	const unresolved = -1;
	const visiting = -2;
	const depths = new Int32Array(graph.nodes.length).fill(unresolved);
	function resolve(index: number): number {
		if (depths[index] === visiting) return kindRanks[index];
		if (depths[index] !== unresolved) return depths[index];
		if (parentStarts[index] === parentStarts[index + 1]) {
			depths[index] = 0;
			return 0;
		}
		depths[index] = visiting;
		let depth = kindRanks[index];
		for (let slot = parentStarts[index]; slot < parentStarts[index + 1]; slot++) {
			depth = Math.max(depth, resolve(parents[slot]) + 1);
		}
		depths[index] = depth;
		return depth;
	}
	for (let index = 0; index < depths.length; index++) resolve(index);
	return depths;
}

/** Moves each node next to its deepest parent, in depth order, when its kind alone put it further right. */
export function compactDirectEdgeDepths({ parentStarts, parents }: IndexedTopology, depths: Int32Array): Int32Array {
	const compacted = depths.slice();
	for (const index of indexesByDepth(depths)) {
		if (parentStarts[index] === parentStarts[index + 1]) continue;
		let directDepth = 0;
		for (let slot = parentStarts[index]; slot < parentStarts[index + 1]; slot++) {
			directDepth = Math.max(directDepth, compacted[parents[slot]] + 1);
		}
		if (directDepth < compacted[index]) compacted[index] = directDepth;
	}
	return compacted;
}

function indexesByDepth(depths: Int32Array): Uint32Array {
	const order = new Uint32Array(depths.length);
	for (let index = 0; index < order.length; index++) order[index] = index;
	let count = 0;
	for (const depth of depths) count = Math.max(count, depth + 1);
	return orderByRank(order, { ranks: depths, count });
}

function topologyLayoutOrder(topology: IndexedTopology, depths: Int32Array): string[] {
	const { graph: { nodes }, parentStarts, parents, kindRanks, createdAt } = topology;
	const compare = (left: number, right: number) => compareTopologyNodes(topology, left, right);
	const roots: number[] = [];
	for (let index = 0; index < nodes.length; index++) if (!hasParents(topology, index)) roots.push(index);
	roots.sort(compare);
	const rootOrder = new Uint32Array(nodes.length);
	for (let place = 0; place < roots.length; place++) rootOrder[roots[place]] = place;
	const keys = Array.from(nodes, () => "");
	const visiting = new Uint8Array(nodes.length);
	const twoDigits = (value: number) => (value < 10 ? `0${value}` : String(value));
	const localKey = (index: number) => {
		const node = nodes[index];
		return `${twoDigits(kindRanks[index])}|${node.namespace ?? ""}|${node.kind}|${createdAtNewestFirstKey(createdAt[index])}|${node.name}|${node.id}`;
	};

	function parentKeyFor(index: number): string {
		const start = parentStarts[index];
		const end = parentStarts[index + 1];
		if (start === end) return String(rootOrder[index]).padStart(4, "0");
		if (end - start === 1) return resolve(parents[start]);
		// Inside a cycle the first parent resolved decides the keys, so parents resolve in sorted order.
		let smallest: string | undefined;
		for (const parent of Array.from(parents.subarray(start, end)).sort(compare)) {
			const key = resolve(parent);
			if (smallest === undefined || key < smallest) smallest = key;
		}
		return smallest ?? "";
	}

	function resolve(index: number): string {
		if (keys[index]) return keys[index];
		if (visiting[index]) return localKey(index);
		visiting[index] = 1;
		keys[index] = `${parentKeyFor(index)}>${twoDigits(depths[index])}>${localKey(index)}`;
		visiting[index] = 0;
		return keys[index];
	}

	for (let index = 0; index < nodes.length; index++) resolve(index);
	return keys;
}

/** Node indexes by depth, then layout order, then the nodes' own order. */
export function sortNodesByLayoutOrder(topology: IndexedTopology, depths: Int32Array): Uint32Array {
	const keys = topologyLayoutOrder(topology, depths);
	const order = indexesByDepth(depths);
	for (let start = 0; start < order.length;) {
		let end = start + 1;
		while (end < order.length && depths[order[end]] === depths[order[start]]) end++;
		const column = Array.from(order.subarray(start, end));
		column.sort((left, right) => keys[left].localeCompare(keys[right]) || compareTopologyNodes(topology, left, right));
		order.set(column, start);
		start = end;
	}
	return order;
}

/** Each node belongs to the parent that comes first in the layout order. */
function buildPrimaryChildren({ graph, parentStarts, parents }: IndexedTopology, sorted: Uint32Array): (number[] | undefined)[] {
	const places = new Uint32Array(sorted.length);
	for (let place = 0; place < sorted.length; place++) places[sorted[place]] = place;
	const children = Array.from(graph.nodes, (): number[] | undefined => undefined);
	// Reading nodes in layout order leaves every child list sorted.
	for (const index of sorted) {
		const start = parentStarts[index];
		if (start === parentStarts[index + 1]) continue;
		let primary = parents[start];
		for (let slot = start + 1; slot < parentStarts[index + 1]; slot++) {
			if (places[parents[slot]] < places[primary]) primary = parents[slot];
		}
		const siblings = children[primary];
		if (siblings) siblings.push(index);
		else children[primary] = [index];
	}
	return children;
}

/** Node positions by index. */
export interface TopologyPositions {
	x: Float64Array;
	y: Float64Array;
	placed: Uint8Array;
}

export function buildTopologyPositions(
	topology: IndexedTopology,
	sorted: Uint32Array,
	depths: Int32Array,
	layout: TopologyLayoutMetrics = DEFAULT_TOPOLOGY_LAYOUT,
	branchStarts?: Set<number>,
	sections?: Section[],
): TopologyPositions {
	const { graph, indexById, hasChildren } = topology;
	const { nodes, references: refs } = graph;
	const nodeYStep = layout.nodeHeight + layout.rowGap;
	const primaryChildren = buildPrimaryChildren(topology, sorted);
	const x = new Float64Array(nodes.length);
	const y = new Float64Array(nodes.length);
	const placed = new Uint8Array(nodes.length);
	const visited = new Uint8Array(nodes.length);
	const visiting = new Uint8Array(nodes.length);
	function place(index: number, left: number, top: number) {
		x[index] = left;
		y[index] = top;
		placed[index] = 1;
	}
	const nodeX = (index: number) => CANVAS_PADDING + depths[index] * (layout.nodeWidth + layout.columnGap);

	function layoutNode(index: number, topY: number): number {
		if (visited[index]) return topY;
		if (visiting[index]) {
			place(index, nodeX(index), topY);
			visited[index] = 1;
			return topY + nodeYStep;
		}

		visiting[index] = 1;
		let firstChildY = topY;
		let lastChildY = topY;
		let nextY = topY;
		const children = primaryChildren[index] ?? [];
		for (let slot = 0; slot < children.length; slot++) {
			const child = children[slot];
			const beforeChildY = nextY;
			nextY = layoutNode(child, nextY);
			lastChildY = placed[child] ? y[child] : beforeChildY;
			if (slot === 0) firstChildY = lastChildY;
			if (primaryChildren[child]) nextY += SUBTREE_GAP;
		}

		const top = children.length > 0 ? (firstChildY + lastChildY) / 2 : topY;
		place(index, nodeX(index), top);
		visited[index] = 1;
		visiting[index] = 0;
		return Math.max(nextY, top + nodeYStep);
	}

	let cursorY = CANVAS_PADDING;
	function placeSupport(ids: readonly string[], shared: boolean) {
		const step = shared ? nodeYStep : SUPPORT_HEIGHT + layout.rowGap;
		const width = shared ? layout.nodeWidth : SUPPORT_WIDTH;
		const columns = shared ? 3 : 4;
		let i = 0;
		for (const id of ids) {
			if (!shared && (refs?.consumers.get(id)?.size ?? 0) > 1) continue;
			const index = indexById.get(id);
			if (index !== undefined) {
				place(index, CANVAS_PADDING + (i % columns) * (width + 18), cursorY + Math.floor(i / columns) * step);
				visited[index] = 1;
			}
			i++;
		}
		cursorY += Math.ceil(i / columns) * step;
	}

	const ownedRoots: number[] = [];
	const standaloneRoots: number[] = [];
	for (const index of sorted) {
		if (hasParents(topology, index)) continue;
		(primaryChildren[index] ? ownedRoots : standaloneRoots).push(index);
	}
	const orderedRoots = ownedRoots.length + standaloneRoots.length > 0 ? ownedRoots.concat(standaloneRoots) : sorted;
	const visible = new Map<string, number[]>();
	for (const index of orderedRoots) {
		const { id, kind, summary } = nodes[index];
		if (hasChildren[index] || hasParents(topology, index) || refs?.byRoot.has(id) || (summary.dynamic && !refs?.consumers.has(id))) {
			const group = visible.get(kind);
			if (group) group.push(index);
			else visible.set(kind, [index]);
		}
	}
	for (const [label, roots] of visible) {
		sections?.push({ label, top: cursorY, count: roots.length });
		for (const root of roots) {
			const beforeRootY = cursorY;
			cursorY = layoutNode(root, cursorY);
			const support = refs?.byRoot.get(nodes[root].id);
			if (support) placeSupport(support, false);
			const branches = primaryChildren[root] || support;
			if (branches) branchStarts?.add(beforeRootY);
			if (cursorY > beforeRootY) cursorY += branches ? ROOT_GROUP_GAP : STANDALONE_GROUP_GAP;
		}
	}

	if (refs?.shared.length) {
		const shared = new Map<string, string[]>();
		for (const id of refs.shared) {
			const node = graph.nodesById.get(id);
			if (!node) continue;
			const group = shared.get(node.kind);
			if (group) group.push(id);
			else shared.set(node.kind, [id]);
		}
		for (const [kind, ids] of shared) {
			sections?.push({ label: `Shared ${kind}s`, top: cursorY, count: ids.length });
			placeSupport(ids, true);
		}
	}
	for (const index of sorted) {
		if (!visited[index]) cursorY = layoutNode(index, cursorY) + ROOT_GROUP_GAP;
	}

	return { x, y, placed };
}
