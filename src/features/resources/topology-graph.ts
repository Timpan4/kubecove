import { referenceIndex, type References } from "./topology-references";
import type { ResourceTopology, TopologyNode } from "@/lib/types";

export type TopologyRelationEdge = ResourceTopology["edges"][number];

export interface TopologyGraph {
	references?: References;
	nodes: TopologyNode[];
	nodeIds: Set<string>;
	nodesById: Map<string, TopologyNode>;
	edges: TopologyRelationEdge[];
	parents: Map<string, string[]>;
	children: Map<string, string[]>;
	incomingEdges: Map<string, TopologyRelationEdge[]>;
	outgoingEdges: Map<string, TopologyRelationEdge[]>;
	// Every endpoint of a raw edge, including edges whose other end is absent from the graph.
	edgeEndpointIds: Set<string>;
}

export interface TopologySelection {
	nodeIds: Set<string>;
	edgeIds: Set<string>;
}

export function resourceTopologyNodeId(
	cluster: string,
	apiVersion: string,
	kind: string,
	namespace: string | null | undefined,
	name: string,
): string {
	return `${cluster}:${apiVersion}:${kind}:${namespace ?? ""}:${name}`;
}

export function pushMapValue<K, V>(map: Map<K, V[]>, key: K, value: V): void {
	const values = map.get(key);
	if (values) {
		values.push(value);
		return;
	}
	map.set(key, [value]);
}

export function buildTopologyGraph(topology: ResourceTopology): TopologyGraph {
	// The last node or edge of an id wins and keeps the first one's place.
	const nodesById = new Map<string, TopologyNode>();
	for (const node of topology.nodes) nodesById.set(node.id, node);
	const nodes = Array.from(nodesById.values());
	const nodeIds = new Set(nodesById.keys());
	const edgesById = new Map<string, TopologyRelationEdge>();
	const edgeEndpointIds = new Set<string>();
	for (const edge of topology.edges) {
		edgesById.set(edge.id, edge);
		edgeEndpointIds.add(edge.source);
		edgeEndpointIds.add(edge.target);
	}
	const edges: TopologyRelationEdge[] = [];
	const parents = new Map<string, string[]>();
	const children = new Map<string, string[]>();
	const incomingEdges = new Map<string, TopologyRelationEdge[]>();
	const outgoingEdges = new Map<string, TopologyRelationEdge[]>();
	for (const edge of edgesById.values()) {
		if (!nodesById.has(edge.source) || !nodesById.has(edge.target)) continue;
		edges.push(edge);
		pushMapValue(parents, edge.target, edge.source);
		pushMapValue(children, edge.source, edge.target);
		pushMapValue(incomingEdges, edge.target, edge);
		pushMapValue(outgoingEdges, edge.source, edge);
	}

	return {
		references: referenceIndex(nodes, parents, children, nodeIds),
		nodes,
		nodeIds,
		nodesById,
		edges,
		parents,
		children,
		incomingEdges,
		outgoingEdges,
		edgeEndpointIds,
	};
}

function visitDescendants(graph: TopologyGraph, nodeId: string, selection: TopologySelection) {
	const { nodeIds, edgeIds } = selection;
	for (const edge of graph.outgoingEdges.get(nodeId) ?? []) {
		if (edgeIds.has(edge.id)) continue;
		edgeIds.add(edge.id);
		if (!nodeIds.has(edge.target)) {
			nodeIds.add(edge.target);
			visitDescendants(graph, edge.target, selection);
		}
	}
}

export function selectedTopologyPath(
	graph: TopologyGraph,
	selectedNodeId: string | null,
): TopologySelection {
	const selection = { nodeIds: new Set<string>(), edgeIds: new Set<string>() };
	const { nodeIds, edgeIds } = selection;
	if (!selectedNodeId || !graph.nodeIds.has(selectedNodeId)) {
		return selection;
	}

	nodeIds.add(selectedNodeId);
	const visitAncestors = (nodeId: string) => {
		for (const edge of graph.incomingEdges.get(nodeId) ?? []) {
			if (edgeIds.has(edge.id)) continue;
			edgeIds.add(edge.id);
			if (!nodeIds.has(edge.source)) {
				nodeIds.add(edge.source);
				visitAncestors(edge.source);
			}
		}
	};

	visitAncestors(selectedNodeId);
	visitDescendants(graph, selectedNodeId, selection);
	const refs = graph.references;
	if (refs) {
		for (const id of nodeIds) {
			for (const support of refs.byRoot.get(id) ?? []) nodeIds.add(support);
		}
		for (const root of refs.consumers.get(selectedNodeId)?.keys() ?? []) nodeIds.add(root);
	}
	return selection;
}

export function selectedTopologyRootSubtree(
	graph: TopologyGraph,
	selectedNodeId: string | null,
): TopologySelection {
	const selection = { nodeIds: new Set<string>(), edgeIds: new Set<string>() };
	const { nodeIds } = selection;
	if (!selectedNodeId || !graph.nodeIds.has(selectedNodeId)) {
		return selection;
	}

	const rootIds = new Set<string>();
	const visitAncestors = (nodeId: string, visited = new Set<string>()) => {
		if (visited.has(nodeId)) return;
		visited.add(nodeId);
		const incomingEdges = graph.incomingEdges.get(nodeId) ?? [];
		if (incomingEdges.length === 0) {
			rootIds.add(nodeId);
			return;
		}
		for (const edge of incomingEdges) visitAncestors(edge.source, visited);
	};

	visitAncestors(selectedNodeId);
	const refs = graph.references;
	const users = refs?.consumers.get(selectedNodeId);
	if (refs?.placed.has(selectedNodeId) && users) {
		for (const root of users.keys()) rootIds.add(root);
	}
	for (const rootId of rootIds) {
		nodeIds.add(rootId);
		if (!users || users.size === 1) {
			for (const support of refs?.byRoot.get(rootId) ?? []) nodeIds.add(support);
		}
		visitDescendants(graph, rootId, selection);
	}
	return selection;
}
