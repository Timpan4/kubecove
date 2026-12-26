import type { ResourceTopology } from "./types";

const RUNS_PODS = new Set(["Deployment", "DaemonSet", "StatefulSet", "CronJob", "Job", "ReplicaSet", "ReplicationController", "Pod"]);
const NONE = -1;
const VISITING = -2;
const SHARED = -3;

/** The browser mock of `topology_workloads` in Rust. Both follow topology-groups-contract.json. */
export function mockTopologyWorkloads({ nodes, edges }: Pick<ResourceTopology, "nodes" | "edges">): number[] {
	const positions = new Map(nodes.map((node, index) => [node.id, index]));
	const sameNamespace = (a: number, b: number) => (nodes[a].namespace ?? null) === (nodes[b].namespace ?? null);
	const parents = new Int32Array(nodes.length).fill(NONE);
	for (const edge of edges) {
		const owner = positions.get(edge.source);
		const owned = positions.get(edge.target);
		if (owner === undefined || owned === undefined || owner === owned || !sameNamespace(owner, owned)) continue;
		if (parents[owned] === NONE || owner < parents[owned]) parents[owned] = owner;
	}

	const roots = topmostOwners(parents);
	const headsPods = new Uint8Array(nodes.length);
	for (const [index, node] of nodes.entries()) if (RUNS_PODS.has(node.kind)) headsPods[roots[index]] = 1;

	const claimedBy = new Int32Array(nodes.length).fill(NONE);
	for (const [user, node] of nodes.entries()) {
		const head = roots[user];
		for (const reference of node.references ?? []) {
			const used = positions.get(reference.target);
			if (used === undefined || headsPods[roots[used]] || !headsPods[head] || !sameNamespace(user, used)) continue;
			claimedBy[used] = claimedBy[used] === NONE || claimedBy[used] === head ? head : SHARED;
		}
	}
	return Array.from(roots, (root, index) => (headsPods[root] ? root : Math.max(claimedBy[index], NONE)));
}

function topmostOwners(parents: Int32Array): Int32Array {
	const roots = new Int32Array(parents.length).fill(NONE);
	for (let start = 0; start < parents.length; start++) {
		const path: number[] = [];
		let current = start;
		let root: number;
		for (;;) {
			if (roots[current] === VISITING) {
				root = Math.min(...path.slice(path.indexOf(current)));
				break;
			}
			if (roots[current] !== NONE) {
				root = roots[current];
				break;
			}
			roots[current] = VISITING;
			path.push(current);
			if (parents[current] === NONE) {
				root = current;
				break;
			}
			current = parents[current];
		}
		for (const node of path) roots[node] = root;
	}
	return roots;
}
