import { compactFocus, usageForConsumer, usageLabel } from "./topology-references";
import {
	type CoordinateExtent,
	MarkerType,
	Position,
} from "@xyflow/system";
import type {
	ResourceTopology,
	TopologyMode,
} from "@/lib/types";
import { ownershipNodeHandles } from "./topology-edge-layer";
import {
	buildTopologyGraph,
	type TopologyGraph,
	selectedTopologyPath,
	selectedTopologyRootSubtree,
} from "./topology-graph";
import {
	SUPPORT_HEIGHT,
	SUPPORT_WIDTH,
	buildTopologyPositions,
	CANVAS_PADDING,
	compareNodesByLayoutOrder,
	EDGE_PATH_OPTIONS,
	NODE_HEIGHT,
	NODE_WIDTH,
	topologyColumnDepth,
	topologyLayoutOrder,
	topologySortKeys,
} from "./topology-layout";
import { buildStandaloneGroups } from "./topology-standalone-groups";
import {
	ACTIVE_EDGE_CLASS,
	type BuildFlowTopologyOptions,
	type FlowTopology,
	type FlowTopologyBounds,
	type FlowTopologyEdge,
	type FlowTopologyNode,
	type FlowTopologySelectionIndex,
	INACTIVE_EDGE_CLASS,
	type OwnershipMapViewportSize,
} from "./topology-types";

export { resourceTopologyNodeId } from "./topology-graph";
export type {
	BuildFlowTopologyOptions,
	FlowTopology,
	FlowTopologyBounds,
	FlowTopologyEdge,
	FlowTopologyNode,
	FlowTopologyNodeData,
	FlowTopologySelectionIndex,
} from "./topology-types";

const SVELTE_TOPOLOGY_LAYOUT = {
	nodeWidth: 408,
	nodeHeight: 98,
	columnGap: 112,
	rowGap: 30,
};
const SVELTE_STANDALONE_NODE_WIDTH = 320;
// Resource nodes come in two sizes, so they share two read-only handle arrays instead of
// allocating three objects per node; Svelte Flow copies handles into its own internals.
const RESOURCE_NODE_HANDLES = ownershipNodeHandles(SVELTE_TOPOLOGY_LAYOUT.nodeWidth, SVELTE_TOPOLOGY_LAYOUT.nodeHeight);
const STANDALONE_NODE_HANDLES = ownershipNodeHandles(SVELTE_STANDALONE_NODE_WIDTH, SVELTE_TOPOLOGY_LAYOUT.nodeHeight);
const SVELTE_MIN_ZOOM = 0.12;
const SVELTE_MAX_ZOOM = 1.4;
const FIT_PADDING = 0.08;
const PAN_PADDING_RATIO = 0.42;
const MIN_PAN_PADDING = 180;
const MAX_PAN_PADDING = 720;

interface TopologyPoint {
	x: number;
	y: number;
}

interface TopologyViewport extends TopologyPoint {
	zoom: number;
}

function ownershipMapBoundaryPadding(
	viewportSize: OwnershipMapViewportSize,
): TopologyPoint {
	return {
		x: Math.min(
			MAX_PAN_PADDING,
			Math.max(MIN_PAN_PADDING, viewportSize.width * PAN_PADDING_RATIO),
		),
		y: Math.min(
			MAX_PAN_PADDING,
			Math.max(MIN_PAN_PADDING, viewportSize.height * PAN_PADDING_RATIO),
		),
	};
}
const ZERO_TRANSLATE_EXTENT: CoordinateExtent = [
	[0, 0],
	[0, 0],
];

function finitePositiveNumber<Value>(value: Value): number | null {
	const numericValue = Number(value);
	if (numericValue !== value || !Number.isFinite(numericValue) || numericValue <= 0) return null;
	return numericValue;
}

function nodeDimension(node: FlowTopologyNode, dimension: "width" | "height"): number {
	return (
		finitePositiveNumber(node[dimension]) ??
		finitePositiveNumber(node.measured?.[dimension]) ??
		(dimension === "width" ? NODE_WIDTH : NODE_HEIGHT)
	);
}

function absoluteTopologyNodePosition(
	nodesById: ReadonlyMap<string, FlowTopologyNode>,
	node: FlowTopologyNode,
): TopologyPoint {
	let x = node.position.x;
	let y = node.position.y;
	let parentId = node.parentId;
	const visitedParentIds = new Set<string>();

	while (parentId) {
		if (visitedParentIds.has(parentId)) break;
		visitedParentIds.add(parentId);
		const parent = nodesById.get(parentId);
		if (!parent) break;
		x += parent.position.x;
		y += parent.position.y;
		parentId = parent.parentId;
	}

	return { x, y };
}

function clampMapZoom(zoom: number): number {
	return Math.min(SVELTE_MAX_ZOOM, Math.max(SVELTE_MIN_ZOOM, zoom));
}

function compactDirectEdgeDepths(
	graph: ReturnType<typeof buildTopologyGraph>,
	depthById: Map<string, number>,
): Map<string, number> {
	const compacted = new Map(depthById);
	const nodesByDepth = [...graph.nodes].sort(
		(a, b) => (depthById.get(a.id) ?? 0) - (depthById.get(b.id) ?? 0),
	);
	for (const node of nodesByDepth) {
		const parentIds = graph.parents.get(node.id) ?? [];
		if (parentIds.length === 0) continue;
		let directDepth = 0;
		for (const parentId of parentIds) {
			directDepth = Math.max(directDepth, (compacted.get(parentId) ?? 0) + 1);
		}
		const currentDepth = compacted.get(node.id) ?? directDepth;
		if (directDepth < currentDepth) compacted.set(node.id, directDepth);
	}
	return compacted;
}

export function getFlowTopologyBounds(
	nodes: FlowTopologyNode[],
	nodesToBound: FlowTopologyNode[] = nodes,
): FlowTopologyBounds | null {
	if (nodesToBound.length === 0) return null;

	const nodesById = new Map(nodes.map((node) => [node.id, node]));
	let left = Number.POSITIVE_INFINITY;
	let top = Number.POSITIVE_INFINITY;
	let right = Number.NEGATIVE_INFINITY;
	let bottom = Number.NEGATIVE_INFINITY;

	for (const node of nodesToBound) {
		const position = absoluteTopologyNodePosition(nodesById, node);
		left = Math.min(left, position.x);
		top = Math.min(top, position.y);
		right = Math.max(right, position.x + nodeDimension(node, "width"));
		bottom = Math.max(bottom, position.y + nodeDimension(node, "height"));
	}

	if (!Number.isFinite(left + top + right + bottom)) return null;
	return { left, top, right, bottom, width: right - left, height: bottom - top };
}

function fitFlowTopologyViewport(
	bounds: FlowTopologyBounds,
	viewportSize: OwnershipMapViewportSize,
	selectedY?: number,
	fitReferences = false,
): TopologyViewport {
	const widthZoom = (viewportSize.width * (1 - FIT_PADDING * 2)) / Math.max(1, bounds.width);
	const heightZoom = (viewportSize.height * (1 - FIT_PADDING * 2)) / Math.max(1, bounds.height);
	// A tall graph cannot fit even at minimum zoom. Keep its columns readable
	// and allow vertical panning. A selection anchors the view on that resource.
	const fitWidth = (selectedY !== undefined && !fitReferences) || heightZoom < SVELTE_MIN_ZOOM;
	const zoom = Math.min(1, clampMapZoom(fitWidth ? widthZoom : Math.min(widthZoom, heightZoom)));
	const centerX = bounds.left + bounds.width / 2;
	const centerY = selectedY !== undefined && zoom > heightZoom ? selectedY : bounds.top + bounds.height / 2;

	return {
		x: viewportSize.width / 2 - centerX * zoom,
		y: viewportSize.height / 2 - centerY * zoom,
		zoom,
	};
}

export function buildFlowTopology(
	topology: ResourceTopology,
	selectedNodeId: string | null,
	mode: TopologyMode = "ownership",
	options: BuildFlowTopologyOptions = {},
): FlowTopology {
	const graph = buildTopologyGraph(topology);
	return applyFlowTopologySelectionWithIndex(
		layoutFlowTopologyGraph(graph, selectedNodeId, mode, options),
		{ graph },
		selectedNodeId,
	);
}

export function buildFlowTopologyLayout(
	topology: ResourceTopology,
	selectedNodeIdForExpansion: string | null,
	mode: TopologyMode = "ownership",
	options: BuildFlowTopologyOptions = {},
): FlowTopology {
	return layoutFlowTopologyGraph(buildTopologyGraph(topology), selectedNodeIdForExpansion, mode, options);
}

export function layoutFlowTopologyGraph(
	graph: TopologyGraph,
	selectedNodeIdForExpansion: string | null,
	mode: TopologyMode = "ownership",
	options: BuildFlowTopologyOptions = {},
): FlowTopology {
	const sortKeys = topologySortKeys(graph);
	const depthById = compactDirectEdgeDepths(graph, topologyColumnDepth(graph));
	const orderById = topologyLayoutOrder(graph, depthById, sortKeys);
	const compareNodes = compareNodesByLayoutOrder(orderById, depthById, sortKeys.compare);
	const sortedNodes = [...graph.nodes].sort(compareNodes);
	const branchStarts = mode === "ownership" ? new Set<number>() : undefined;
	const sections: NonNullable<FlowTopology["sections"]> = [];
	const positions = buildTopologyPositions(graph, sortedNodes, depthById, compareNodes, SVELTE_TOPOLOGY_LAYOUT, branchStarts, sections);
	const standaloneGroups =
		mode === "networkFlow"
			? {
					groupNodes: [],
					standaloneIds: new Set<string>(),
					groupIdByNodeId: new Map<string, string>(),
					positionsById: new Map<string, { x: number; y: number }>(),
				}
			: buildStandaloneGroups(
					graph,
					positions,
					compareNodes,
					new Set<string>(),
					false,
					options.expandedStandaloneKinds ?? new Set<string>(),
					selectedNodeIdForExpansion,
					{
						nodeHeight: SVELTE_TOPOLOGY_LAYOUT.nodeHeight,
						standaloneNodeWidth: SVELTE_STANDALONE_NODE_WIDTH,
				},
			);
	const groupNodes = standaloneGroups.groupNodes.map<FlowTopologyNode>((group) => {
		const width = group.style?.width ?? SVELTE_TOPOLOGY_LAYOUT.nodeWidth;
		const height = group.style?.height ?? SVELTE_TOPOLOGY_LAYOUT.nodeHeight;
		return {
			id: group.id,
			type: "standaloneKindGroup",
			position: group.position,
			data: {
				resource: null,
				label: group.data.kind,
				selected: false,
				connected: false,
				kind: group.data.kind,
				count: group.data.count,
				nodeIds: group.data.nodeIds,
				expanded: group.data.expanded,
				dimmed: group.data.dimmed,
			},
			draggable: false,
			connectable: false,
			focusable: false,
			selectable: true,
			width,
			height,
			measured: { width, height },
			style: `width: ${width}px; height: ${height}px`,
			zIndex: group.zIndex,
		};
	});
	const nodes = sortedNodes.filter((node) => {
		if (!standaloneGroups.standaloneIds.has(node.id)) return true;
		return standaloneGroups.groupIdByNodeId.has(node.id);
	}).map<FlowTopologyNode>((node) => {
		const standalone = standaloneGroups.groupIdByNodeId.has(node.id);
		const compact = graph.references?.placed.has(node.id) && graph.references.consumers.get(node.id)?.size === 1;
		const width = compact ? SUPPORT_WIDTH : standalone ? SVELTE_STANDALONE_NODE_WIDTH : SVELTE_TOPOLOGY_LAYOUT.nodeWidth;
		const height = compact ? SUPPORT_HEIGHT : SVELTE_TOPOLOGY_LAYOUT.nodeHeight;
		return {
			id: node.id,
			type: "ownershipResource",
			position:
				standaloneGroups.positionsById.get(node.id) ??
				positions.get(node.id) ??
				{ x: CANVAS_PADDING, y: CANVAS_PADDING },
			data: {
				node,
				resource: node.selectable ? node.summary : null,
				label: node.name,
				compact,
				shared: graph.references?.placed.has(node.id) && (graph.references.consumers.get(node.id)?.size ?? 0) > 1,
				branchStart: branchStarts?.has(positions.get(node.id)?.y ?? -1),
				usage: graph.references ? usageLabel(graph, node.id) : undefined,
				selected: false,
				connected: false,
				dimmed: false,
				showPortHints: mode === "networkFlow",
			},
			selected: false,
			draggable: false,
			connectable: false,
			focusable: true,
			parentId: standaloneGroups.groupIdByNodeId.get(node.id),
			extent: standalone ? "parent" : undefined,
			sourcePosition: Position.Right,
			targetPosition: Position.Left,
			handles: compact ? [] : standalone ? STANDALONE_NODE_HANDLES : RESOURCE_NODE_HANDLES,
			width,
			height,
			// The style fixes the node's box to this size. Svelte Flow keeps a
			// replaced node's measured handle bounds only when the node carries
			// `measured`; without it, every replaced node is measured again.
			measured: { width, height },
			style: `width: ${width}px; height: ${height}px`,
			zIndex: standalone ? 1 : undefined,
		};
	});
	const edges = graph.edges.map<FlowTopologyEdge>((edge) => {
		return {
			id: edge.id,
			source: edge.source,
			target: edge.target,
			type: "smoothstep",
			data: { relation: edge.relation },
			pathOptions: EDGE_PATH_OPTIONS,
			animated: false,
			focusable: false,
			markerEnd: {
				type: MarkerType.ArrowClosed,
				width: 14,
				height: 14,
				color: "var(--muted-foreground)",
			},
			style: [
				"stroke: var(--muted-foreground)",
				"stroke-width: 1.6",
				"opacity: 0.62",
			].join("; "),
		};
	});
	return { nodes: [...groupNodes, ...nodes], edges, sections };
}

export function buildFlowTopologySelectionIndex(topology: ResourceTopology): FlowTopologySelectionIndex {
	return { graph: buildTopologyGraph(topology) };
}

export function applyFlowTopologySelectionWithIndex(
	graphTopology: FlowTopology,
	index: FlowTopologySelectionIndex,
	selectedNodeId: string | null,
): FlowTopology {
	if (!selectedNodeId) return graphTopology;

	const selectedPath = selectedTopologyPath(index.graph, selectedNodeId);
	if (selectedPath.nodeIds.size === 0) return graphTopology;

	const refs = index.graph.references;
	const showReferences = refs?.placed.has(selectedNodeId) && refs.consumers.has(selectedNodeId);
	const nodes = graphTopology.nodes.map<FlowTopologyNode>((node) => {
		if (node.type === "standaloneKindGroup") {
			const nodeIds = node.data.nodeIds ?? [];
			const dimmed = !nodeIds.some((nodeId) => selectedPath.nodeIds.has(nodeId));
			return selectionVariant(nodeVariants, node, dimmed ? "d" : "", () => ({
				...node,
				data: { ...node.data, dimmed },
			}));
		}

		const dimmed = !selectedPath.nodeIds.has(node.id);
		// Unrelated cards keep their layout label across every selection.
		if (dimmed) {
			const cached = nodeVariants.get(node)?.get("d");
			if (cached) return cached;
		}
		const selected = selectedNodeId === node.id;
		const connected = !dimmed && !selected;
		const referenceStop = showReferences && !dimmed;
		const usage = connected && refs ? usageForConsumer(refs, selectedNodeId, node.id) ?? node.data.usage : node.data.usage;
		const state = dimmed ? "d" : `${selected ? "s" : "c"}${referenceStop ? "r" : ""}${usage ?? ""}`;
		return selectionVariant(nodeVariants, node, state, () => ({
			...node,
			data: { ...node.data, selected, connected, dimmed, referenceStop, usage },
			selected,
		}));
	});
	const edges = graphTopology.edges.map<FlowTopologyEdge>((edge) => {
		const active = selectedPath.edgeIds.has(edge.id);
		return selectionVariant(edgeVariants, edge, active ? "a" : "", () => {
			const stroke = active ? "var(--primary)" : "var(--muted-foreground)";
			return {
				...edge,
				animated: false,
				class: active ? ACTIVE_EDGE_CLASS : INACTIVE_EDGE_CLASS,
				markerEnd: {
					type: MarkerType.ArrowClosed,
					width: active ? 18 : 14,
					height: active ? 18 : 14,
					color: stroke,
				},
				style: [
					`stroke: ${stroke}`,
					`stroke-width: ${active ? 2.6 : 1.6}`,
					`stroke-dasharray: ${active ? "8 8" : "none"}`,
					`opacity: ${active ? 1 : 0.2}`,
				].join("; "),
			};
		});
	});

	return { nodes, edges };
}

// Svelte Flow reuses its internal node only when the node object is the same
// one it saw before. Returning one object per layout element and selection
// state means a new selection replaces only the elements whose state changed.
// Keys are the layout's own objects, so a new layout drops the old variants.
const nodeVariants = new WeakMap<FlowTopologyNode, Map<string, FlowTopologyNode>>();
const edgeVariants = new WeakMap<FlowTopologyEdge, Map<string, FlowTopologyEdge>>();

function selectionVariant<T extends object>(
	variants: WeakMap<T, Map<string, T>>,
	base: T,
	state: string,
	build: () => T,
): T {
	let byState = variants.get(base);
	if (!byState) {
		byState = new Map();
		variants.set(base, byState);
	}
	let variant = byState.get(state);
	if (!variant) {
		variant = build();
		byState.set(state, variant);
	}
	return variant;
}

export function filterFlowTopologyToSelectedRoot(
	graphTopology: FlowTopology,
	index: FlowTopologySelectionIndex,
	selectedNodeId: string | null,
): FlowTopology {
	if (!selectedNodeId) return graphTopology;

	const rootSubtree = selectedTopologyRootSubtree(index.graph, selectedNodeId);
	if (rootSubtree.nodeIds.size === 0) return graphTopology;

	const graphNodeIds = new Set(rootSubtree.nodeIds);
	for (const node of graphTopology.nodes) {
		const nodeIds = node.data.nodeIds ?? [];
		if (nodeIds.some((nodeId) => rootSubtree.nodeIds.has(nodeId))) {
			graphNodeIds.add(node.id);
		}
	}

	const nodes = graphTopology.nodes.filter((node) => graphNodeIds.has(node.id));
	const visibleNodeIds = new Set(nodes.map((node) => node.id));
	const edges = graphTopology.edges.filter(
		(edge) =>
			rootSubtree.edgeIds.has(edge.id) &&
			visibleNodeIds.has(edge.source) &&
			visibleNodeIds.has(edge.target),
	);

	return { nodes: index.graph.references ? compactFocus(nodes, index.graph.references, selectedNodeId) : nodes, edges };
}

export function getTopologyTranslateExtent(
	nodes: FlowTopologyNode[],
	viewportSize: OwnershipMapViewportSize,
): CoordinateExtent {
	return topologyTranslateExtentFromBounds(getFlowTopologyBounds(nodes), viewportSize);
}

export function topologyTranslateExtentFromBounds(
	bounds: FlowTopologyBounds | null,
	viewportSize: OwnershipMapViewportSize,
): CoordinateExtent {
	if (!bounds || viewportSize.width <= 0 || viewportSize.height <= 0) return ZERO_TRANSLATE_EXTENT;
	const { left, top, right, bottom } = bounds;
	const padding = ownershipMapBoundaryPadding(viewportSize);
	const zoomSlack = {
		x: viewportSize.width / SVELTE_MIN_ZOOM,
		y: viewportSize.height / SVELTE_MIN_ZOOM,
	};
	return [
		[left - padding.x - zoomSlack.x, top - padding.y - zoomSlack.y],
		[right + padding.x + zoomSlack.x, bottom + padding.y + zoomSlack.y],
	];
}

function topologyViewportFitKey(
	nodes: FlowTopologyNode[],
	nodesToFit: FlowTopologyNode[],
	edges: FlowTopologyEdge[],
	selectedNodeId: string | null,
	fittingSelection: boolean,
): string {
	const nodesById = new Map(nodes.map((node) => [node.id, node]));
	const nodeParts = nodesToFit
		.map((node) => {
			const position = absoluteTopologyNodePosition(nodesById, node);
			return [
				node.id,
				node.parentId ?? "",
				node.type ?? "",
				position.x,
				position.y,
				nodeDimension(node, "width"),
				nodeDimension(node, "height"),
			].join(":");
		})
		.sort();
	return [
		fittingSelection ? "selected" : "all",
		selectedNodeId ?? "",
		nodeParts.join("|"),
		fittingSelection ? "" : edges.map((edge) => edge.id).sort().join("|"),
	].join("::");
}

export interface FlowTopologyFitPlan {
	key: string;
	viewport: { x: number; y: number; zoom: number };
	focused: boolean;
}

export function prepareFlowTopologyFit(
	nodes: FlowTopologyNode[],
	edges: FlowTopologyEdge[],
	selectedNodeId: string | null,
) {
	const selectedPathNodes = selectedNodeId
		? nodes.filter((node) => node.data.selected || node.data.connected)
		: [];
	const focused = selectedPathNodes.length > 0;
	const nodesToFit = focused ? selectedPathNodes : nodes;
	const bounds = getFlowTopologyBounds(nodes, nodesToFit);
	if (!bounds) return null;
	const selected = selectedPathNodes.find((node) => node.data.selected);
	const selectedTop = selected?.parentId
		? absoluteTopologyNodePosition(new Map(nodes.map((node) => [node.id, node])), selected).y
		: selected?.position.y;
	return {
		bounds,
		fitReferences: focused && selectedPathNodes.some(node => node.data.usage),
		selectedY: selected && selectedTop !== undefined ? selectedTop + nodeDimension(selected, "height") / 2 : undefined,
		key: topologyViewportFitKey(nodes, nodesToFit, edges, selectedNodeId, focused),
		focused,
	};
}

export function flowTopologyFitForViewport(
	fit: ReturnType<typeof prepareFlowTopologyFit>,
	viewportKey: string,
	viewportSize: OwnershipMapViewportSize,
): FlowTopologyFitPlan | null {
	if (!fit || viewportSize.width <= 0 || viewportSize.height <= 0) return null;
	return {
		key: `${viewportKey}::${fit.key}`,
		viewport: fitFlowTopologyViewport(fit.bounds, viewportSize, fit.selectedY, fit.fitReferences),
		focused: fit.focused,
	};
}

export function buildFlowTopologyFitPlan(
	nodes: FlowTopologyNode[],
	edges: FlowTopologyEdge[],
	selectedNodeId: string | null,
	viewportKey: string,
	viewportSize: OwnershipMapViewportSize,
): FlowTopologyFitPlan | null {
	return flowTopologyFitForViewport(prepareFlowTopologyFit(nodes, edges, selectedNodeId), viewportKey, viewportSize);
}
