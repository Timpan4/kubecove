import type { NodeBase } from "@xyflow/system";
import { CANVAS_PADDING, type IndexedTopology, NODE_HEIGHT, kindRank, type TopologyPositions } from "./topology-layout";

export interface StandaloneKindGroupNodeData extends Record<string, unknown> {
	kind: string;
	count: number;
	nodeIds: string[];
	dimmed: boolean;
	expanded: boolean;
}

export type StandaloneKindGroupGraphNode = NodeBase<
	StandaloneKindGroupNodeData,
	"standaloneKindGroup"
> & {
	style?: Record<string, number>;
};

export interface StandaloneGroupLayoutOptions {
	nodeHeight?: number;
	standaloneNodeWidth?: number;
}

export interface StandaloneGroups {
	groupNodes: StandaloneKindGroupGraphNode[];
	/** Nodes shown inside an expanded group, by node index. */
	members: Map<number, StandaloneMember>;
	/** 1 for each node index that belongs to a group, expanded or not. */
	isStandalone: Uint8Array;
}

export interface StandaloneMember {
	groupId: string;
	position: { x: number; y: number };
}

const STANDALONE_GROUP_COLUMNS = 3;
export const STANDALONE_NODE_WIDTH = 260;
const STANDALONE_GROUP_HEADER_HEIGHT = 38;
const STANDALONE_COLLAPSED_HEIGHT = 42;
const STANDALONE_GROUP_PADDING = 14;
const STANDALONE_GROUP_COLUMN_GAP = 14;
const STANDALONE_GROUP_ROW_GAP = 10;
const STANDALONE_GROUP_GAP = 24;

function standaloneGroupId(kind: string): string {
	return `standalone-kind:${kind}`;
}

function standaloneGroupWidth(columns: number, standaloneNodeWidth: number): number {
	return (
		STANDALONE_GROUP_PADDING * 2 +
		columns * standaloneNodeWidth +
		Math.max(0, columns - 1) * STANDALONE_GROUP_COLUMN_GAP
	);
}

function standaloneGroupHeight(rows: number, nodeHeight: number): number {
	return (
		STANDALONE_GROUP_HEADER_HEIGHT +
		STANDALONE_GROUP_PADDING * 2 +
		rows * nodeHeight +
		Math.max(0, rows - 1) * STANDALONE_GROUP_ROW_GAP
	);
}

function standaloneCollapsedGroupWidth(count: number): number {
	return Math.min(360, Math.max(190, 156 + String(count).length * 8));
}

export function buildStandaloneGroups(
	{ graph, parentStarts, hasChildren }: IndexedTopology,
	sorted: Uint32Array,
	positions: TopologyPositions,
	expandedStandaloneKinds: ReadonlySet<string>,
	selectedNodeId: string | null,
	layout: StandaloneGroupLayoutOptions = {},
): StandaloneGroups {
	const nodeHeight = layout.nodeHeight ?? NODE_HEIGHT;
	const standaloneNodeWidth = layout.standaloneNodeWidth ?? STANDALONE_NODE_WIDTH;
	const isStandalone = new Uint8Array(sorted.length);
	const groupedByKind = new Map<string, number[]>();
	let ownedBottom = Number.NEGATIVE_INFINITY;
	for (const index of sorted) {
		const { id, kind, summary } = graph.nodes[index];
		if (
			hasChildren[index] || parentStarts[index] !== parentStarts[index + 1] ||
			summary.dynamic || graph.references?.placed.has(id)
		) {
			if (positions.placed[index]) ownedBottom = Math.max(ownedBottom, positions.y[index] + nodeHeight);
			continue;
		}
		isStandalone[index] = 1;
		const bucket = groupedByKind.get(kind);
		if (bucket) bucket.push(index);
		else groupedByKind.set(kind, [index]);
	}
	if (ownedBottom === Number.NEGATIVE_INFINITY) ownedBottom = CANVAS_PADDING - STANDALONE_GROUP_GAP;

	const groupNodes: StandaloneKindGroupGraphNode[] = [];
	const members = new Map<number, StandaloneMember>();
	let cursorY = ownedBottom + STANDALONE_GROUP_GAP;
	for (const [kind, indexes] of Array.from(groupedByKind.entries()).sort(
		([a], [b]) => {
			const rank = kindRank(a) - kindRank(b);
			return rank !== 0 ? rank : a.localeCompare(b);
		},
	)) {
		const nodeIds = indexes.map((index) => graph.nodes[index].id);
		const expanded =
			expandedStandaloneKinds.has(kind) ||
			(selectedNodeId !== null && nodeIds.includes(selectedNodeId));
		const columns = Math.min(STANDALONE_GROUP_COLUMNS, Math.max(1, indexes.length));
		const rows = expanded ? Math.ceil(indexes.length / columns) : 0;
		const groupId = standaloneGroupId(kind);
		const width = expanded
			? standaloneGroupWidth(columns, standaloneNodeWidth)
			: standaloneCollapsedGroupWidth(indexes.length);
		const height = expanded
			? standaloneGroupHeight(rows, nodeHeight)
			: STANDALONE_COLLAPSED_HEIGHT;
		groupNodes.push({
			id: groupId,
			type: "standaloneKindGroup",
			position: { x: CANVAS_PADDING, y: cursorY },
			data: {
				kind,
				count: indexes.length,
				nodeIds,
				dimmed: false,
				expanded,
			},
			draggable: false,
			selectable: true,
			connectable: false,
			style: { width, height },
			zIndex: 0,
		});
		if (expanded) {
			for (let slot = 0; slot < indexes.length; slot++) {
				members.set(indexes[slot], {
					groupId,
					position: {
						x:
							STANDALONE_GROUP_PADDING +
							(slot % columns) * (standaloneNodeWidth + STANDALONE_GROUP_COLUMN_GAP),
						y:
							STANDALONE_GROUP_HEADER_HEIGHT +
							STANDALONE_GROUP_PADDING +
							Math.floor(slot / columns) * (nodeHeight + STANDALONE_GROUP_ROW_GAP),
					},
				});
			}
		}
		cursorY += height + STANDALONE_GROUP_GAP;
	}

	return { groupNodes, members, isStandalone };
}
