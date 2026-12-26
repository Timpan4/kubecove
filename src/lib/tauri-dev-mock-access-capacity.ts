import type {
	AccessBinding,
	AccessExplanation,
	AccessExplanationRequest,
	CapacityChain,
	CapacityChainRequest,
	CapacityProvider,
} from "./access-capacity-types";
import type { DeliveryObjectRef } from "./delivery-types";
import type { MockHandler } from "./tauri-dev-mock-contract";

/** Access explanation, the capacity chain and grouped topology. */
const READ_AT = "2026-06-29T09:25:00Z";

export const ACCESS_CAPACITY_STATES = ["base", "namespace-denied", "access-allowed", "rbac-denied", "bindings-denied", "review-failed"] as const;
export type AccessCapacityState = (typeof ACCESS_CAPACITY_STATES)[number];
let state: AccessCapacityState = "base";

/** `namespace-denied` changes capacity reads. The later ones change access reads. */
export function configureAccessCapacity(next: AccessCapacityState): void {
	state = next;
}

const API = {
	Pod: "v1", ResourceQuota: "v1", LimitRange: "v1", Deployment: "apps/v1", ReplicaSet: "apps/v1", HorizontalPodAutoscaler: "autoscaling/v2",
	ScaledObject: "keda.sh/v1alpha1", NodePool: "karpenter.sh/v1", NodeClaim: "karpenter.sh/v1",
	RoleBinding: "rbac.authorization.k8s.io/v1", Role: "rbac.authorization.k8s.io/v1", ClusterRole: "rbac.authorization.k8s.io/v1",
} as const;

/** The quota the base rows already hold, with its UID. */
const quotaRef = (cluster: string): DeliveryObjectRef => ({ ...ref(cluster, "ResourceQuota", "compute-limits"), uid: "mock-payments-quota" });

function ref(cluster: string, kind: keyof typeof API, name: string, namespace: string | undefined = "payments"): DeliveryObjectRef {
	return { cluster, apiVersion: API[kind], kind, ...(namespace && { namespace }), name, uid: `mock-${name}` };
}
const clusterRef = (cluster: string, kind: keyof typeof API, name: string) => ref(cluster, kind, name, "");

const PENDING = "reports-worker-6c9d7f5b44-tq8zn";
const UNSCHEDULABLE = "0/3 nodes are available: 1 node(s) had untolerated taint {dedicated: gpu}, 2 Insufficient cpu.";
const REFUSED = 'pods "exports-api-5d6c8b9f7c-9wlzv" is forbidden: exceeded quota: compute-limits, requested: requests.cpu=500m, used: requests.cpu=1700m, limited: requests.cpu=2';
const NO_PROVIDERS: CapacityProvider[] = [
	{ provider: "keda", state: "notInstalled", objects: [] },
	{ provider: "karpenter", state: "notInstalled", objects: [] },
];

function empty({ clusterContext: cluster, kind, name, namespace, uid }: CapacityChainRequest): CapacityChain {
	return {
		cluster, readAt: READ_AT, object: { cluster, kind, namespace, name, ...(uid && { uid }) }, owners: [], findings: [],
		requests: [], constraints: [], autoscalers: [], quotas: [], limitRanges: [], providers: NO_PROVIDERS, gaps: [],
	};
}

function limits(cluster: string): Pick<CapacityChain, "limitRanges"> {
	return {
		limitRanges: [{
			object: ref(cluster, "LimitRange", "container-defaults"),
			limits: [{ appliesTo: "Container", resource: "cpu", max: "4", defaultRequest: "100m", defaultLimit: "500m" }],
		}],
	};
}

/** A Pod with a node selector that no node with room satisfies. */
function pendingPod(base: CapacityChain): CapacityChain {
	const { cluster, object } = base;
	const quota = {
		object: quotaRef(cluster), scopes: [],
		limits: [{ resource: "requests.cpu", used: "4", hard: "20", perPod: "3", short: false }],
	};
	return {
		...base,
		...limits(cluster),
		owners: [ref(cluster, "ReplicaSet", "reports-worker-6c9d7f5b44"), ref(cluster, "Deployment", "reports-worker")],
		findings: [
			{ kind: "unsatisfiedConstraint", summary: "None of the 3 nodes meets the node selector pool=batch.", object },
			{ kind: "insufficientRoom", summary: "No node currently has enough unrequested cpu. The Pod requests 3.", object },
		],
		pods: { desired: 4, running: 2, waiting: 2 },
		pending: {
			object,
			condition: { conditionType: "PodScheduled", status: "False", reason: "Unschedulable", message: UNSCHEDULABLE, lastTransitionAt: "2026-06-29T09:12:00Z" },
			events: [{ name: "reports-worker.17a", reason: "FailedScheduling", message: UNSCHEDULABLE, count: 6, lastSeenAt: "2026-06-29T09:24:00Z", source: "default-scheduler" }],
			reasons: { source: "PodScheduled condition", nodes: 3, reasons: [{ nodes: 1, text: "node(s) had untolerated taint {dedicated: gpu}" }, { nodes: 2, text: "Insufficient cpu" }] },
		},
		requests: [{ resource: "cpu", amount: "3", basis: "containers + sidecars" }, { resource: "memory", amount: "1.5Gi", basis: "init container migrate + sidecars" }],
		constraints: [{ label: "Node selector", value: "pool=batch", field: "spec.nodeSelector" }],
		measured: { pods: 2, sampledAt: "2026-06-29T09:24:30Z", amounts: [{ resource: "cpu", used: "5460m", requested: "6" }, { resource: "memory", used: "2.2Gi", requested: "3Gi" }] },
		autoscalers: [{
			object: ref(cluster, "HorizontalPodAutoscaler", "reports-worker"), min: 1, max: 6, current: 2, desired: 4,
			conditions: [{ conditionType: "ScalingActive", status: "True", reason: "ValidMetricFound" }],
			metrics: [{ name: "cpu", measured: "91% of requests", target: "70% of requests" }],
		}],
		quotas: [quota],
		nodes: {
			read: 3, podsRead: 41, notCompared: [],
			nodes: [
				{
					name: "worker-batch-01", obstacles: [{ kind: "nodeSelector", detail: "pool=batch" }],
					amounts: [{ resource: "cpu", allocatable: "4", requested: "2600m", unrequested: "1400m", short: true }, { resource: "memory", allocatable: "16Gi", requested: "6Gi", unrequested: "10Gi", short: false }],
				},
				{
					name: "worker-batch-02", obstacles: [{ kind: "cordoned", detail: "" }, { kind: "nodeSelector", detail: "pool=batch" }],
					amounts: [{ resource: "cpu", allocatable: "4", requested: "3500m", unrequested: "500m", short: true }, { resource: "memory", allocatable: "16Gi", requested: "12Gi", unrequested: "4Gi", short: false }],
				},
				{
					name: "worker-gpu-01", obstacles: [{ kind: "taint", detail: "dedicated=gpu:NoSchedule" }, { kind: "nodeSelector", detail: "pool=batch" }],
					amounts: [{ resource: "cpu", allocatable: "8", requested: "7", unrequested: "1", short: true }, { resource: "memory", allocatable: "64Gi", requested: "20Gi", unrequested: "44Gi", short: false }],
				},
			],
		},
		providers: [
			{
				provider: "keda", state: "read",
				objects: [{
					object: ref(cluster, "ScaledObject", "reports-worker"), relation: "Targets this workload",
					facts: [{ label: "Replicas", value: "1 to 6 allowed" }, { label: "Triggers", value: "cpu" }],
					conditions: [],
				}],
			},
			{
				provider: "karpenter", state: "read",
				objects: [{
					object: clusterRef(cluster, "NodePool", "batch"), relation: "Owns 2 of the nodes",
					facts: [{ label: "cpu limit", value: "8 of 8 in use" }],
					conditions: [],
				}],
			},
		],
	};
}

/** A Deployment whose Pods the quota refuses, so no Pod exists to schedule. */
function quotaExhausted(base: CapacityChain): CapacityChain {
	const { cluster } = base;
	const quota = quotaRef(cluster);
	return {
		...base,
		...limits(cluster),
		findings: [{ kind: "quotaExhausted", summary: "ResourceQuota compute-limits refused a Pod. It asked for requests.cpu 500m, and 200m is left.", object: quota }],
		pods: { desired: 2, running: 0, waiting: 0 },
		creation: {
			controller: ref(cluster, "ReplicaSet", "exports-api-5d6c8b9f7c"), desired: 2, observed: 0,
			condition: { conditionType: "ReplicaFailure", status: "True", reason: "FailedCreate", message: REFUSED },
			events: [{ name: "exports-api.18b", reason: "FailedCreate", message: REFUSED, count: 14, lastSeenAt: "2026-06-29T09:20:00Z", source: "replicaset-controller" }],
			quotas: [{ object: quota, limits: [{ resource: "requests.cpu", used: "1800m", hard: "2", refused: "500m" }] }],
		},
		requests: [{ resource: "cpu", amount: "500m", basis: "containers" }],
		quotas: [{
			object: quota, scopes: [],
			limits: [{ resource: "pods", used: "9", hard: "50", perPod: "1", short: false }, { resource: "requests.cpu", used: "1800m", hard: "2", perPod: "500m", short: true }],
		}],
		nodes: {
			read: 3, podsRead: 41, notCompared: [],
			nodes: [{ name: "worker-batch-01", obstacles: [], amounts: [{ resource: "cpu", allocatable: "4", requested: "2600m", unrequested: "1400m", short: false }] }],
		},
	};
}

/** Running Pods without a sample, so the autoscaler cannot act. */
function missingMetric(base: CapacityChain): CapacityChain {
	const { cluster } = base;
	const autoscaler = ref(cluster, "HorizontalPodAutoscaler", "payments-api");
	return {
		...base,
		findings: [{ kind: "missingMetric", summary: "HorizontalPodAutoscaler payments-api has no value for cpu, so it cannot scale on it.", object: autoscaler }],
		pods: { desired: 3, running: 3, waiting: 0 },
		requests: [{ resource: "cpu", amount: "250m", basis: "containers" }],
		autoscalers: [{
			object: autoscaler, min: 2, max: 8, current: 3, desired: 3,
			conditions: [{ conditionType: "ScalingActive", status: "False", reason: "FailedGetResourceMetric", message: "the HPA was unable to compute the replica count: failed to get cpu utilization" }],
			metrics: [{ name: "cpu", target: "70% of requests" }],
		}],
		nodes: {
			read: 3, podsRead: 41, notCompared: [],
			nodes: [{ name: "worker-batch-01", obstacles: [], amounts: [{ resource: "cpu", allocatable: "4", requested: "2600m", unrequested: "1400m", short: false }] }],
		},
		gaps: [{ reason: "missing", message: "Measured use: the metrics API has no sample of the 3 running Pods." }],
	};
}

const denied = (what: string) => ({ reason: "denied" as const, message: `${what}: you have no permission.` });

export function capacityChainMock(request: CapacityChainRequest): CapacityChain {
	const base = empty(request);
	const chain = request.name === PENDING ? pendingPod(base)
		: request.name === "exports-api" ? quotaExhausted(base)
		: request.name === "payments-api" && request.kind === "Deployment" ? missingMetric(base)
		: base;
	if (state !== "namespace-denied") return chain;
	// The namespace's supporting objects and every node are unreadable. The opened object is not.
	const { cluster, readAt, object, owners, pending, requests, constraints } = chain;
	return {
		cluster, readAt, object, owners, requests, constraints, findings: [],
		...(pending && { pending: { ...pending, events: [] } }),
		providers: [{ provider: "keda", state: "unreadable", objects: [] }, { provider: "karpenter", state: "unreadable", objects: [] }],
		gaps: ["Events of the Pod", "Pods of the workload", "HorizontalPodAutoscalers", "ResourceQuotas", "LimitRanges", "Nodes", "KEDA ScaledObjects", "Karpenter NodePools"].map(denied),
	};
}

export function accessExplanationMock({ clusterContext: cluster, target }: AccessExplanationRequest): AccessExplanation {
	const base = {
		cluster, readAt: READ_AT, target, identity: { username: "alice", groups: ["developers", "system:authenticated"] },
		bindings: [], omittedBindings: 0, unboundRoles: [], omittedRoles: 0, gaps: [],
	};
	const notAllowed = { outcome: "noOpinion" as const };
	if (state === "rbac-denied") {
		return {
			...base, decision: notAllowed,
			summary: "Kubernetes does not allow this now. No observed binding explains why, because some RBAC objects were not read.",
			gaps: [denied("RoleBindings in other namespaces"), denied("ClusterRoleBindings"), denied("ClusterRoles")],
		};
	}
	const reader = { verbs: ["get", "list", "watch"], apiGroups: [""], resources: ["pods", "services", "configmaps"], resourceNames: [], nonResourceUrls: [] };
	const binding = {
		binding: ref(cluster, "RoleBinding", "payments-oncall"), subjects: [{ kind: "User", name: "alice" }], role: ref(cluster, "Role", "payments-reader"),
	};
	if (state === "access-allowed") {
		const granted: AccessBinding = {
			binding: ref(cluster, "RoleBinding", "payments-developers"), subjects: [{ kind: "Group", name: "developers" }],
			role: clusterRef(cluster, "ClusterRole", "workload-viewer"), evidence: "matches", differences: [],
			rule: { verbs: ["get", "list", "watch"], apiGroups: ["apps"], resources: ["*"], resourceNames: [], nonResourceUrls: [] },
		};
		return {
			...base, decision: { outcome: "allowed", reason: 'RBAC: allowed by RoleBinding "payments-developers/payments"' }, bindings: [granted],
			summary: "Kubernetes allows this now, and 1 observed binding matches it.",
		};
	}
	const { kind } = target;
	const wanted = kind === "resource" ? target : undefined;
	const nearly: AccessBinding = {
		...binding, evidence: "nearly", rule: reader,
		differences: [
			...(reader.verbs.includes(target.verb) ? [] : [{ field: "verb" as const, wanted: target.verb, allowed: reader.verbs }]),
			...(wanted?.apiGroup ? [{ field: "apiGroup" as const, wanted: wanted.apiGroup, allowed: reader.apiGroups }] : []),
			...(wanted && !reader.resources.includes(wanted.resource) ? [{ field: "resource" as const, wanted: wanted.resource, allowed: reader.resources }] : []),
		],
	};
	const editor = { verbs: ["*"], apiGroups: ["apps"], resources: ["deployments", "deployments/scale"], resourceNames: [], nonResourceUrls: [] };
	const evidence = { ...base, bindings: [nearly], unboundRoles: [{ role: clusterRef(cluster, "ClusterRole", "workload-editor"), rule: editor, bindingGaps: [] }] };
	if (state === "bindings-denied") {
		// The binding that allows this is in the list that the user may not read.
		const gaps = [denied("ClusterRoleBindings")];
		return {
			...evidence, decision: { outcome: "allowed" }, gaps, unboundRoles: evidence.unboundRoles.map((role) => ({ ...role, bindingGaps: gaps })),
			summary: "Kubernetes allows this now. No observed binding explains why, because some RBAC objects were not read.",
		};
	}
	if (state === "review-failed") {
		return {
			...evidence, summary: "Kubernetes gave no decision. The bindings below do not replace one.",
			gaps: [{ reason: "unavailable", message: "Fresh decision: the read failed." }],
		};
	}
	return { ...evidence, decision: notAllowed, summary: "Kubernetes does not allow this now, and no observed binding matches it. 1 comes close." };
}

interface AccessCapacityArgs {
	request?: object;
}

export const accessCapacityHandlers = {
	// SAFETY: only the typed wrapper invokes this command, with a complete request.
	get_access_explanation: ({ request }: AccessCapacityArgs) => accessExplanationMock(request as AccessExplanationRequest),
	// SAFETY: only the typed wrapper invokes this command, with a complete request.
	get_capacity_chain: ({ request }: AccessCapacityArgs) => capacityChainMock(request as CapacityChainRequest),
} satisfies Record<string, MockHandler>;
