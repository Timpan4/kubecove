import { mockTopologyWorkloads } from "./tauri-dev-mock-topology-groups";
import type { ResourceSummary, ResourceTopology, TopologyNode } from "./types";

/** The scale fixture. `rust/test-fixtures/topology_scale.rs` builds the same resources. */
export const SCALE_WORKLOADS = 5000;
export const SCALE_NAMESPACES = 120;
export const SCALE_DENIED_NAMESPACE = "tenant-007";
const CREATED = "2026-06-01T00:00:00Z";

const pad = (value: number, width: number) => String(value).padStart(width, "0");
export const scaleNamespace = (app: number) => `tenant-${pad(app % SCALE_NAMESPACES, 3)}`;
export const scaleWorkload = (app: number) => `app-${pad(app, 4)}`;

/**
 * Each workload is a Deployment, its ReplicaSet and its Pod. Every tenth needs attention and
 * every tenth has its own ConfigMap. Each namespace has one ConfigMap that all of its workloads use.
 */
export function scaleTopology(cluster: string, workloads = SCALE_WORKLOADS): ResourceTopology {
	const nodes: TopologyNode[] = [];
	const edges: ResourceTopology["edges"] = [];
	const add = (kind: string, apiVersion: string, namespace: string, name: string, extra: Partial<ResourceSummary> = {}): TopologyNode => {
		const summary: ResourceSummary = {
			kind, cluster, name, namespace, apiVersion, age: "23d", createdAt: CREATED, health: "healthy", status: kind === "ConfigMap" ? undefined : "Running", ...extra,
		};
		const node: TopologyNode = {
			id: `${cluster}:${apiVersion}:${kind}:${namespace}:${name}`, kind, name, namespace, status: summary.status, health: summary.health, selectable: true, summary,
		};
		nodes.push(node);
		return node;
	};
	const own = (source: TopologyNode, target: TopologyNode) => edges.push({ id: `${source.id}->${target.id}`, source: source.id, target: target.id, relation: "owns" });

	const shared = Array.from({ length: Math.min(SCALE_NAMESPACES, workloads) }, (_, index) => add("ConfigMap", "v1", scaleNamespace(index), "shared-config"));
	for (let app = 0; app < workloads; app++) {
		const namespace = scaleNamespace(app);
		const name = scaleWorkload(app);
		const state: Partial<ResourceSummary> = app % 10 === 0 ? { health: "attention", status: "Pending" } : {};
		const deployment = add("Deployment", "apps/v1", namespace, name, { ...state, ready: app % 10 === 0 ? "0/1" : "1/1" });
		const replicaSet = add("ReplicaSet", "apps/v1", namespace, `${name}-rs`, { ownerRef: `Deployment/${name}` });
		const pod = add("Pod", "v1", namespace, `${name}-pod`, { ...state, ownerRef: `ReplicaSet/${name}-rs`, restarts: 0 });
		own(deployment, replicaSet);
		own(replicaSet, pod);
		deployment.references = [{ target: shared[app % SCALE_NAMESPACES].id, usage: "environment" }];
		if (app % 10 === 5) deployment.references.push({ target: add("ConfigMap", "v1", namespace, `${name}-config`).id, usage: "files" });
	}
	return { nodes, edges, workloads: mockTopologyWorkloads({ nodes, edges }), warnings: [] };
}

let built: ResourceTopology | undefined;
/** The mocks' copy for `mock-dev`, built once. */
export const mockScaleTopology = (): ResourceTopology => (built ??= scaleTopology("mock-dev"));
