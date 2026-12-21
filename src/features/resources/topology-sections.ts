import type { TopologyNode } from "@/lib/types";
import { CANVAS_PADDING } from "./topology-layout";
import type { FlowTopology, FlowTopologyNode } from "./topology-types";

export interface Section {
	label: string;
	top: number;
	count: number;
}

// Sections only affect the display. The source graph remains available for
// selecting a hidden resource from the table and returning to the full map.
export function sectionView(graph: FlowTopology, definitions: Section[], toggles: ReadonlySet<string>, focus: boolean): FlowTopology {
	const sections = focus ? [] : [...definitions];
	const tail = { label: focus ? "Shared with other workloads" : "Unlinked resources", top: Infinity, count: 0 };
	let selected: FlowTopologyNode | undefined;
	let width = 408;
	for (const node of graph.nodes) {
		if (node.data.selected) selected = node;
		if (node.parentId) continue;
		width = Math.max(width, node.position.x + (node.width ?? 0) - CANVAS_PADDING);
		if (focus ? node.data.shared : node.type === "standaloneKindGroup") {
			tail.top = Math.min(tail.top, node.position.y);
			tail.count += node.data.count ?? 1;
		}
	}
	if (tail.count) sections.push(tail);
	if (!sections.length || (!focus && sections.length === 1 && sections[0].count === 1)) return graph;
	const headers: FlowTopologyNode[] = [];
	const offsets: (number | null)[] = [];
	let shift = 0;
	for (const [i, section] of sections.entries()) {
		const next = sections[i + 1]?.top ?? Infinity;
		const key = `section:${section.label}`;
		const expanded = !toggles.has(key) || !!selected && (selected.parentId ? section === tail : selected.position.y >= section.top && selected.position.y < next);
		const height = 40;
		headers.push({
			id: key, type: "ownershipSection", position: { x: CANVAS_PADDING, y: section.top + shift },
			data: { label: section.label, kind: key, count: section.count, resource: null, expanded, selected: false, connected: false },
			width, height, measured: { width, height }, style: `width: ${width}px; height: ${height}px`,
			draggable: false, connectable: false, selectable: false, focusable: false,
			ariaLabel: `${section.label} section, ${section.count}, ${expanded ? "expanded" : "collapsed"}`,
		});
		shift += 56;
		offsets.push(expanded ? shift : null);
		if (!expanded) shift -= next - section.top;
	}
	const hidden = new Set<string>();
	const nodes: FlowTopologyNode[] = [];
	for (const node of graph.nodes) {
		let lo = 0, hi = sections.length;
		while (lo < hi) {
			const mid = (lo + hi) >>> 1;
			if (sections[mid].top <= node.position.y) lo = mid + 1;
			else hi = mid;
		}
		const index = node.parentId ? sections.length - 1 : lo - 1;
		const delta = index < 0 ? 0 : offsets[index];
		if (delta === null) { hidden.add(node.id); continue; }
		if (!delta || node.parentId) { nodes.push(node); continue; }
		const first = node.position.y === sections[index].top;
		nodes.push({
			...node,
			data: first && node.data.branchStart ? { ...node.data, branchStart: false } : node.data,
			position: { ...node.position, y: node.position.y + delta },
		});
	}
	nodes.unshift(...headers);
	const edges = hidden.size ? graph.edges.filter(edge => !hidden.has(edge.source) && !hidden.has(edge.target)) : graph.edges;
	return { nodes, edges };
}

export function groupRoots(roots: TopologyNode[]) {
	const kinds = new Map<string, TopologyNode[]>();
	for (const root of roots) {
		const group = kinds.get(root.kind);
		if (group) group.push(root);
		else kinds.set(root.kind, [root]);
	}
	return kinds;
}
