import type { TopologyNode, TopologyReference } from "@/lib/types";
import type { TopologyGraph } from "./topology-graph";
import type { FlowTopologyNode } from "./topology-types";

const labels = {
	environment: "Environment variables",
	files: "Mounted files",
	service: "Service selector",
	storage: "Storage",
	imagePull: "Image pull",
};

export interface References {
	// A repeated reference from a Deployment, ReplicaSet and Pod is one branch.
	consumers: Map<string, Map<string, Set<TopologyReference["usage"]>>>;
	byRoot: Map<string, string[]>;
	shared: string[];
	placed: Set<string>;
}

export function referenceIndex(nodes: TopologyNode[], parents: TopologyGraph["parents"],
	children: TopologyGraph["children"], ids: Set<string>): References | undefined {
	if (!nodes.some(n => n.references?.length)) return;
	const consumers: References["consumers"] = new Map();
	const byRoot = new Map<string, string[]>();
	const shared: string[] = [];
	const placed = new Set<string>();
	for (const node of nodes) {
		if (!node.references?.length) continue;
		let root = node.id;
		let steps = 0;
		while (steps++ < nodes.length) {
			const parent = parents.get(root)?.[0];
			if (!parent) break;
			root = parent;
		}
		if (parents.has(root)) continue;
		for (const { target, usage } of node.references) {
			if (!ids.has(target) || root === target) continue;
			let users = consumers.get(target);
			if (!users) { users = new Map(); consumers.set(target, users); }
			let uses = users.get(root);
			if (!uses) { uses = new Set(); users.set(root, uses); }
			uses.add(usage);
		}
	}
	for (const [id, users] of consumers) {
		// Never move an owned resource out of its real tree.
		if (parents.has(id) || children.has(id)) continue;
		placed.add(id);
		if (users.size > 1) shared.push(id);
		for (const root of users.keys()) {
			placed.add(root);
			const list = byRoot.get(root) ?? [];
			list.push(id);
			byRoot.set(root, list);
		}
	}
	return { consumers, byRoot, shared, placed };
}

export function usageLabel(graph: TopologyGraph, id: string): string | undefined {
	const users = graph.references?.consumers.get(id);
	if (users && users.size > 1) return `Used by ${users.size}`;
}

export function usageForConsumer(refs: References | undefined, target: string, root: string) {
	const uses = refs?.consumers.get(target)?.get(root);
	return uses && Array.from(uses, u => labels[u]).join(", ");
}

// Filtering distant trees leaves gaps. Preserve the relative coordinates of
// each tree, moving only whole rows and the single shared resource.
export function compactFocus(nodes: FlowTopologyNode[], refs: References, selected: string) {
	if (!refs.placed.has(selected) && !nodes.some(n => refs.placed.has(n.id))) return nodes;
	const ordered = [...nodes].sort((a,b) => a.position.y - b.position.y);
	const positions = new Map<number, number>();
	let previous = 0;
	let y = 0;
	for (const node of ordered) {
		const top = node.position.y;
		y += Math.min(top - previous, 152);
		positions.set(top, y);
		previous = top;
	}
	return nodes.map(node => {
		const top = positions.get(node.position.y) ?? node.position.y;
		return top === node.position.y ? node : {...node, position: {...node.position, y: top}};
	});
}
