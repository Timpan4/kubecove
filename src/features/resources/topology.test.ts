import type { ResourceSummary, ResourceTopology, TopologyNode } from "@/lib/types";
import {
	buildFlowTopologyLayoutState,
	buildFlowTopologyView,
	buildFlowTopologyViewFromLayoutState,
	topologyRailTone,
	topologyReadyText,
	topologyReadyTone,
} from "./topology";

declare function describe(name: string, fn: () => void): void;
declare function test(name: string, fn: () => void): void;
declare function expect<T>(actual: T): {
	not: {
		toBe<Expected>(expected: Expected): void;
		toEqual<Expected>(expected: Expected): void;
	};
	toBe<Expected>(expected: Expected): void;
	toEqual<Expected>(expected: Expected): void;
};

function summary(kind: string, name: string): ResourceSummary {
	return {
		kind,
		cluster: "admin@solid-k8s",
		name,
		namespace: "argocd",
		age: "1m",
		apiVersion: "apps/v1",
		health: "healthy",
	};
}

function node(kind: string, name: string): TopologyNode {
	return {
		id: `${kind}:${name}`,
		kind,
		name,
		namespace: "argocd",
		status: "healthy",
		health: "healthy",
		selectable: true,
		summary: summary(kind, name),
	};
}

function view(
	topology: ResourceTopology,
	selectedNodeId: string | null = null,
	showFullTopologyOnSelection = true,
) {
	return buildFlowTopologyView(topology, {
		mode: "ownership",
		selectedNodeId,
		showFullTopologyOnSelection,
		expandedStandaloneKinds: new Set(),
	}).graph;
}

describe("topology selection", () => {
	test("marks only selected ownership path edges as active", () => {
		const topology: ResourceTopology = {
			nodes: [
				node("Deployment", "argocd-redis"),
				node("ReplicaSet", "argocd-redis-abc"),
				node("Pod", "argocd-redis-abc-123"),
				node("Secret", "argocd-secret"),
			],
			edges: [
				{
					id: "deployment-to-replicaset",
					source: "Deployment:argocd-redis",
					target: "ReplicaSet:argocd-redis-abc",
					relation: "owns",
				},
				{
					id: "replicaset-to-pod",
					source: "ReplicaSet:argocd-redis-abc",
					target: "Pod:argocd-redis-abc-123",
					relation: "creates",
				},
				{
					id: "deployment-to-secret",
					source: "Deployment:argocd-redis",
					target: "Secret:argocd-secret",
					relation: "targets",
				},
			],
			warnings: [],
		};
		const selected = view(topology, "Pod:argocd-redis-abc-123");

		const activeEdge = selected.edges.find(
			(edge) => edge.id === "replicaset-to-pod",
		);
		const inactiveEdge = selected.edges.find(
			(edge) => edge.id === "deployment-to-secret",
		);

		// Svelte Flow's own `animated` dash stays off; App.css moves the dashes of the active class.
		expect(activeEdge?.animated).toBe(false);
		expect(inactiveEdge?.animated).toBe(false);
		expect(activeEdge?.class).toBe("ownership-map-edge-active");
		expect(inactiveEdge?.class).toBe("ownership-map-edge-inactive");
		expect(activeEdge?.style?.includes("stroke-dasharray: 8 8")).toBe(true);
		expect(inactiveEdge?.style?.includes("stroke-dasharray: none")).toBe(true);

		expect(
			selected.nodes.find((node) => node.id === "Secret:argocd-secret")?.data
				.dimmed,
		).toBe(true);
		expect(
			selected.nodes.find((node) => node.id === "Pod:argocd-redis-abc-123")
				?.data.selected,
		).toBe(true);
	});

	test("filters topology selection to the selected root ownership tree", () => {
		const topology: ResourceTopology = {
			nodes: [
				node("Deployment", "api"),
				node("ReplicaSet", "api-abc"),
				node("Pod", "api-abc-1"),
				node("Pod", "api-abc-2"),
				node("Deployment", "web"),
				node("ReplicaSet", "web-abc"),
				node("Pod", "web-abc-1"),
			],
			edges: [
				{
					id: "api-deployment-to-rs",
					source: "Deployment:api",
					target: "ReplicaSet:api-abc",
					relation: "owns",
				},
				{
					id: "api-rs-to-pod-1",
					source: "ReplicaSet:api-abc",
					target: "Pod:api-abc-1",
					relation: "creates",
				},
				{
					id: "api-rs-to-pod-2",
					source: "ReplicaSet:api-abc",
					target: "Pod:api-abc-2",
					relation: "creates",
				},
				{
					id: "web-deployment-to-rs",
					source: "Deployment:web",
					target: "ReplicaSet:web-abc",
					relation: "owns",
				},
				{
					id: "web-rs-to-pod",
					source: "ReplicaSet:web-abc",
					target: "Pod:web-abc-1",
					relation: "creates",
				},
			],
			warnings: [],
		};
		const filtered = view(topology, "Pod:api-abc-1", false);

		expect(filtered.nodes.map((item) => item.id)).toEqual([
			"Deployment:api",
			"ReplicaSet:api-abc",
			"Pod:api-abc-1",
			"Pod:api-abc-2",
		]);
		expect(filtered.edges.map((edge) => edge.id)).toEqual([
			"api-deployment-to-rs",
			"api-rs-to-pod-1",
			"api-rs-to-pod-2",
		]);
	});
	test("keeps a pod collapsed when its owner is absent from the partial topology", () => {
		const pod = node("Pod", "api-1");
		const standalonePod = node("Pod", "lonely");
		const partial: ResourceTopology = {
			nodes: [pod, standalonePod],
			edges: [{ id: "missing-owner", source: "Deployment:api", target: "Pod:api-1", relation: "owns" }],
			warnings: [],
		};
		const expansionOf = (selectedNodeId: string) =>
			view(partial, selectedNodeId, false).nodes.find(
				(item) => item.type === "standaloneKindGroup" && item.data.kind === "Pod",
			)?.data.expanded;

		expect(expansionOf("Pod:api-1")).toBe(false);
		expect(expansionOf("Pod:lonely")).toBe(true);
	});
});

describe("Svelte topology layout", () => {
	test("retains one layout state across connected selections and viewport sizes", () => {
		const topology: ResourceTopology = {
			nodes: [
				node("Deployment", "api"),
				node("Pod", "api-1"),
				node("ConfigMap", "standalone"),
			],
			edges: [
				{
					id: "deployment-to-pod",
					source: "Deployment:api",
					target: "Pod:api-1",
					relation: "owns",
				},
			],
			warnings: [],
		};
		const layoutState = buildFlowTopologyLayoutState(topology, "ownership", new Set(), null);
		const cases = [
			{ selectedNodeId: null, showFullTopologyOnSelection: true, viewportSize: { width: 1280, height: 800 } },
			{ selectedNodeId: "Pod:api-1", showFullTopologyOnSelection: false, viewportSize: { width: 1440, height: 900 } },
		];

		for (const options of cases) {
			const viewOptions = {
				mode: "ownership" as const,
				expandedStandaloneKinds: new Set<string>(),
				...options,
			};
			expect(buildFlowTopologyViewFromLayoutState(layoutState, viewOptions)).toEqual(
				buildFlowTopologyView(topology, viewOptions),
			);
		}
	});

	test("builds separate layouts for mode and standalone expansion changes", () => {
		const topology: ResourceTopology = {
			nodes: [node("Deployment", "api"), node("Pod", "api-1"), node("ConfigMap", "standalone")],
			edges: [
				{
					id: "deployment-to-pod",
					source: "Deployment:api",
					target: "Pod:api-1",
					relation: "owns",
				},
			],
			warnings: [],
		};
		const ownershipState = buildFlowTopologyLayoutState(topology, "ownership", new Set(), null);
		const networkFlowState = buildFlowTopologyLayoutState(topology, "networkFlow", new Set(), null);
		const expandedStandaloneState = buildFlowTopologyLayoutState(
			topology,
			"ownership",
			new Set(["ConfigMap"]),
			"ConfigMap:standalone",
		);

		expect(networkFlowState).not.toBe(ownershipState);
		expect(expandedStandaloneState).not.toBe(ownershipState);
		expect(networkFlowState.layout).not.toEqual(ownershipState.layout);
		expect(expandedStandaloneState.layout).not.toEqual(ownershipState.layout);
	});

	test("compacts direct Job to Pod ownership edges without empty columns", () => {
		const topology: ResourceTopology = {
			nodes: [
				node("Job", "issue-143-failure-control"),
				node("Pod", "issue-143-failure-xj9mv"),
			],
			edges: [
				{
					id: "job-to-pod",
					source: "Job:issue-143-failure-control",
					target: "Pod:issue-143-failure-xj9mv",
					relation: "creates",
				},
			],
			warnings: [],
		};
		const layout = view(topology);
		const job = layout.nodes.find((item) => item.id === "Job:issue-143-failure-control");
		const pod = layout.nodes.find((item) => item.id === "Pod:issue-143-failure-xj9mv");

		expect(job?.width).toBe(326);
		expect(pod?.width).toBe(326);
		if (!job || !pod) throw new Error("Missing Job or Pod card");
		expect(pod.position.x - job.position.x - (job.width ?? 0)).toBe(112);
	});

	test("shows cluster-scoped standalone resources as map groups", () => {
		const crd = node(
			"CustomResourceDefinition",
			"certificates.cert-manager.io",
		);
		const storageClass = node("StorageClass", "csi-cinder-sc-retain");
		crd.namespace = null;
		crd.summary.namespace = null;
		storageClass.namespace = null;
		storageClass.summary.namespace = null;

		const layout = view({ nodes: [crd, storageClass], edges: [], warnings: [] });

		const groups = layout.nodes
			.filter((item) => item.type === "standaloneKindGroup")
			.map((item) => item.data.kind);

		expect(groups).toEqual(["CustomResourceDefinition", "StorageClass"]);
	});
});

describe("topology stoplight tones", () => {
	test("keeps terminal succeeded pods green despite false readiness", () => {
		expect(topologyReadyTone("false", "Succeeded")).toBe("success");
		expect(topologyReadyTone("Completed", "Succeeded")).toBe("success");
		expect(topologyReadyText("false", "Succeeded")).toBe("Completed");
		expect(topologyReadyTone("Not ready", "Running")).toBe("error");
		expect(topologyReadyTone("0/1", "Pending")).toBe("warning");
		expect(topologyReadyTone("0/1", "Running")).toBe("error");
	});

	test("uses live status, readiness, and health for the left rail", () => {
		expect(topologyRailTone("Running", "true")).toBe("success");
		expect(topologyRailTone("Running", "true", "restarted")).toBe("success");
		expect(topologyRailTone("Pending", "0/1")).toBe("warning");
		expect(topologyRailTone("Running", "0/1")).toBe("error");
		expect(topologyRailTone("Running", "true", "attention")).toBe("warning");
		expect(topologyRailTone("Failed", "true")).toBe("error");
		expect(topologyRailTone("Running", "true", "degraded")).toBe("error");
	});
});

describe("supporting resources", () => {
	test("shared configuration keeps both owners independent and appears once", () => {
		const config = node("ConfigMap", "shared");
		const secret = node("Secret", "private");
		const api = node("Cluster", "postgres");
		const pod = node("Pod", "postgres-1");
		const worker = node("Deployment", "worker");
		const workerPod = node("Pod", "worker-1");
		pod.references = [{ target: config.id, usage: "environment" }, { target: secret.id, usage: "files" }];
		worker.references = [{ target: config.id, usage: "files" }];
		const topology: ResourceTopology = {
			nodes: [config, secret, api, pod, worker, workerPod],
			edges: [
				{ id: "pg", source: api.id, target: pod.id, relation: "owns" },
				{ id: "work", source: worker.id, target: workerPod.id, relation: "owns" },
			],
			warnings: [],
		};
		const focused = view(topology, pod.id, false);
		expect(focused.nodes.map(n => n.id).sort()).toEqual([api.id, pod.id, config.id, secret.id].sort());
		expect(focused.edges.map(e => e.id)).toEqual(["pg"]);
		const shared = view(topology, config.id, false);
		expect(shared.nodes.map(n => n.id).sort()).toEqual([api.id, pod.id, worker.id, workerPod.id, config.id].sort());
		expect(shared.edges.length).toBe(2);
		const full = view(topology);
		const y = (id: string) => full.nodes.find(n => n.id === id)?.position.y ?? Number.NaN;
		expect(y(config.id) > Math.max(y(api.id), y(worker.id))).toBe(true);
		expect(y(secret.id) > y(pod.id)).toBe(true);
		// Collapsed kinds should not push the shared card hundreds of rows offscreen.
		topology.nodes.push(...Array.from({ length: 60 }, (_, i) => node("Secret", `unused-${i}`)));
		expect(view(topology).nodes.find(n => n.id === config.id)?.position.y).toBe(y(config.id));
	});
});
