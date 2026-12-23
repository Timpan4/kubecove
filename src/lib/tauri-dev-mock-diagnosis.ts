// Browser mocks for the workload diagnosis, shown in the `workload-diagnosis` shell read phase.
// Each case is one object with the diagnosis `workload_diagnosis/` reads for it.
import type { DeliveryObjectRef } from "./delivery-types";
import type { StorageClaimDiagnosis, StorageDiagnosis, StorageObject } from "./storage-diagnosis";
import type { MockArgs } from "./tauri-dev-mock-contract";
import { workloadDiagnosisPhase } from "./tauri-dev-mock-shell";
import type { HealthAssessment, JsonObject, ResourceDetailsFull, ResourceSummary } from "./types";
import type { WorkloadDiagnosis } from "./workload-diagnosis-types";

const CLUSTER = "mock-dev";
const NAMESPACE = "payments";
const API = {
	Pod: "v1", PersistentVolumeClaim: "v1", ResourceQuota: "v1", Deployment: "apps/v1", ReplicaSet: "apps/v1",
	Job: "batch/v1", CronJob: "batch/v1", HorizontalPodAutoscaler: "autoscaling/v2",
} as const;

const shared = { cluster: CLUSTER, readAt: "2026-06-29T09:25:00Z", owners: [], gaps: [] };
const notEvaluated: HealthAssessment = { state: "notEvaluated", completeness: "complete", winningSources: [], reasons: [], evidence: [] };

function ref(kind: keyof typeof API, name: string, uid: string | null = `mock-${name}`): DeliveryObjectRef {
	return { cluster: CLUSTER, apiVersion: API[kind], kind, namespace: NAMESPACE, name, ...(uid && { uid }) };
}

function details(object: DeliveryObjectRef, status: string, ready: string | undefined, body: JsonObject): ResourceDetailsFull {
	const { kind, name, uid, apiVersion, namespace = null } = object;
	return {
		summary: {
			kind, name, uid, apiVersion, cluster: CLUSTER, namespace, age: "12m", status, ...(ready && { ready }),
			health: "unknown", healthAssessment: notEvaluated,
		},
		yaml: `apiVersion: ${apiVersion}\nkind: ${kind}\nmetadata:\n  name: ${name}\n${namespace ? `  namespace: ${namespace}\n` : ""}`,
		metadata: { name, ...(namespace && { namespace }), ...(uid && { uid }) },
		status: body,
	};
}

const storageObject = ({ apiVersion = "", kind, name, uid }: DeliveryObjectRef): StorageObject => ({ apiVersion, kind, namespace: NAMESPACE, name, uid: uid ?? null });
const clusterObject = (kind: "PersistentVolume" | "StorageClass", name: string): StorageObject =>
	({ apiVersion: kind === "StorageClass" ? "storage.k8s.io/v1" : "v1", kind, namespace: null, name, uid: null });
const rows = (entries: [string, string][]) => entries.map(([label, value]) => ({ label, value }));
const storageOf = (subject: DeliveryObjectRef, ...claims: StorageClaimDiagnosis[]): StorageDiagnosis =>
	({ cluster: CLUSTER, subject: storageObject(subject), readAt: shared.readAt, claims, omittedClaims: 0 });
const noStorage = (subject: DeliveryObjectRef) => storageOf(subject);

const pending = ref("Pod", "reports-worker-6c9d7f5b44-tq8zn");
const partial = ref("Pod", "reports-worker-6c9d7f5b44-w4x2c");
const claim = ref("PersistentVolumeClaim", "reports-scratch");
const reports = ref("Deployment", "reports-worker");
const reportsSet = ref("ReplicaSet", "reports-worker-6c9d7f5b44");
const exportsApi = ref("Deployment", "exports-api");
const exportsSet = ref("ReplicaSet", "exports-api-5d6c8b9f7c");
const nightly = ref("CronJob", "nightly-report");
const failedJob = ref("Job", "nightly-report-29431260");
const doneJob = ref("Job", "nightly-report-29429820");
const failedPod = ref("Pod", "nightly-report-29431260-x7k2p");

const unschedulable = "0/3 nodes are available: 1 node(s) had untolerated taint {dedicated: gpu}, 2 Insufficient cpu.";
const refused = 'pods "exports-api-5d6c8b9f7c-9wlzv" is forbidden: exceeded quota: compute-limits, requested: requests.cpu=500m, used: requests.cpu=1700m, limited: requests.cpu=2';
const pendingStatus = {
	phase: "Pending",
	conditions: [{ type: "PodScheduled", status: "False", reason: "Unschedulable", message: unschedulable, lastTransitionTime: "2026-06-29T09:12:00Z" }],
};
const scheduling = {
	condition: { conditionType: "PodScheduled", status: "False", reason: "Unschedulable", message: unschedulable, lastTransitionAt: "2026-06-29T09:12:00Z" },
	events: [{ name: "reports-worker.17a", reason: "FailedScheduling", message: unschedulable, count: 6, lastSeenAt: "2026-06-29T09:24:00Z", source: "default-scheduler" }],
	reasons: {
		source: "PodScheduled condition", nodes: 3,
		reasons: [{ nodes: 1, text: "node(s) had untolerated taint {dedicated: gpu}" }, { nodes: 2, text: "Insufficient cpu" }],
	},
	requests: [
		{ resource: "cpu", amount: "3", basis: "containers + sidecars" },
		{ resource: "memory", amount: "1.5Gi", basis: "init container migrate + sidecars" },
	],
	constraints: [{ label: "Node selector", value: "pool=batch", field: "spec.nodeSelector" }],
	claims: [{ object: claim, phase: "Bound" }],
};

// The claim both Pods share is bound, so storage is not what keeps them Pending.
const scratch: StorageClaimDiagnosis = {
	claim: { object: storageObject(claim), state: "read" }, phase: "Bound", binding: "verified", findings: [],
	configured: rows([
		["Requested", "20Gi"], ["Access modes", "ReadWriteMany"], ["Volume mode", "Filesystem"], ["StorageClass", "shared-nfs"], ["Volume name", "pv-reports-scratch"],
		["Provisioner", "nfs.csi.k8s.io"], ["Binding mode", "Immediate"], ["Class reclaim policy", "Delete"], ["Volume expansion", "Allowed"],
		["Volume claimRef", `${NAMESPACE}/${claim.name} · UID ${claim.uid}`], ["Volume reclaim policy", "Delete"], ["Volume capacity", "20Gi"],
	]),
	observed: rows([["Phase", "Bound"], ["Actual capacity", "20Gi"], ["Actual access modes", "ReadWriteMany"], ["Volume phase", "Bound"]]),
	unknown: [], volume: { object: clusterObject("PersistentVolume", "pv-reports-scratch"), state: "read" },
	storageClass: { object: clusterObject("StorageClass", "shared-nfs"), state: "read" },
	consumers: [pending, partial].map((pod) => ({ object: storageObject(pod), phase: "Pending", node: null, volumes: ["scratch"], ephemeral: false })), consumersState: "read",
	events: [],
};
const refusedCreation: WorkloadDiagnosis["creation"] = {
	controller: exportsSet, desired: 2, observed: 0,
	condition: { conditionType: "ReplicaFailure", status: "True", reason: "FailedCreate", message: refused },
	events: [{ name: "exports-api.18b", reason: "FailedCreate", message: refused, count: 14, lastSeenAt: "2026-06-29T09:20:00Z", source: "replicaset-controller" }],
	quotas: [{
		object: { ...ref("ResourceQuota", "compute-limits"), uid: "mock-payments-quota" },
		limits: [{ resource: "requests.cpu", used: "1800m", hard: "2", refused: "500m" }],
	}],
};
const refusedStatus = { replicas: 0, conditions: [{ type: "ReplicaFailure", status: "True", reason: "FailedCreate", message: refused }] };

interface MockCase {
	details: ResourceDetailsFull;
	diagnosis?: WorkloadDiagnosis;
	storage?: StorageDiagnosis;
}

/** An object the cases link to. It has nothing to explain itself, but the link must open its own object. */
const link = (object: DeliveryObjectRef, status: string, ready?: string, body: JsonObject = {}): MockCase => ({ details: details(object, status, ready, body) });
const inCluster = (...args: Parameters<typeof clusterObject>): DeliveryObjectRef => {
	const { apiVersion, kind, name } = clusterObject(...args);
	return { cluster: CLUSTER, apiVersion, kind, name, uid: `mock-${name}` };
};

export const diagnosisCases: MockCase[] = [
	{
		details: details(pending, "Pending", "0/1", pendingStatus),
		storage: storageOf(pending, scratch),
		diagnosis: {
			...shared, object: pending, owners: [reportsSet, reports],
			scheduling: {
				...scheduling,
				capacity: {
					nodesRead: 3, podsRead: 41,
					findings: ["No node currently has enough unrequested cpu. The Pod requests 3."],
					nodes: [
						{ name: "worker-batch-01", cordoned: false, amounts: [
							{ resource: "cpu", allocatable: "4", requested: "2600m", unrequested: "1400m", short: true },
							{ resource: "memory", allocatable: "16Gi", requested: "6Gi", unrequested: "10Gi", short: false },
						] },
						{ name: "worker-batch-02", cordoned: true, amounts: [
							{ resource: "cpu", allocatable: "4", requested: "3500m", unrequested: "500m", short: true },
							{ resource: "memory", allocatable: "16Gi", requested: "12Gi", unrequested: "4Gi", short: false },
						] },
						{ name: "worker-gpu-01", cordoned: false, amounts: [
							{ resource: "cpu", allocatable: "8", requested: "7", unrequested: "1", short: true },
							{ resource: "memory", allocatable: "64Gi", requested: "20Gi", unrequested: "44Gi", short: false },
						] },
					],
				},
			},
			autoscalers: [{
				object: ref("HorizontalPodAutoscaler", "reports-worker"), min: 1, max: 6, current: 2, desired: 4,
				conditions: [{ conditionType: "ScalingActive", status: "True", reason: "ValidMetricFound" }],
				metrics: [{ name: "cpu", measured: "91% of requests", target: "70% of requests" }],
			}],
		},
	},
	{
		details: details(partial, "Pending", "0/1", pendingStatus),
		storage: storageOf(partial, scratch),
		diagnosis: {
			...shared, object: partial, owners: [reportsSet, reports], scheduling, autoscalers: [],
			gaps: [{ reason: "denied", message: "Nodes: you have no permission." }],
		},
	},
	{ details: details(claim, "Bound", undefined, { phase: "Bound" }), storage: storageOf(claim, scratch) },
	{
		details: details(exportsApi, "Rolling out", "0/2", refusedStatus),
		diagnosis: { ...shared, object: exportsApi, autoscalers: [], creation: refusedCreation },
	},
	{
		details: details(exportsSet, "Scaling", "0/2", refusedStatus),
		diagnosis: { ...shared, object: exportsSet, owners: [exportsApi], autoscalers: [], creation: refusedCreation },
	},
	{
		details: details(nightly, "Scheduled", undefined, { lastScheduleTime: "2026-06-29T01:00:00Z" }),
		diagnosis: {
			...shared, object: nightly,
			cronJob: {
				schedule: "0 1 * * *", timeZone: "Europe/Stockholm", suspended: false,
				lastScheduleAt: "2026-06-29T01:00:00Z", lastSuccessAt: "2026-06-28T01:04:00Z", olderRuns: 0,
				runs: [
					{ object: failedJob, state: "failed", reason: "BackoffLimitExceeded", failed: 2, startedAt: "2026-06-29T01:00:00Z", finishedAt: "2026-06-29T01:09:00Z" },
					{ object: doneJob, state: "complete", failed: 0, startedAt: "2026-06-28T01:00:00Z", finishedAt: "2026-06-28T01:04:00Z" },
				],
			},
		},
	},
	{
		details: details(failedJob, "Failed", "0/1", { failed: 2, conditions: [{ type: "Failed", status: "True", reason: "BackoffLimitExceeded", message: "Job has reached the specified backoff limit" }] }),
		diagnosis: {
			...shared, object: failedJob, owners: [nightly],
			job: {
				state: "failed", failed: 2, succeeded: 0, active: 0, completions: 1, backoffLimit: 1,
				condition: { conditionType: "Failed", status: "True", reason: "BackoffLimitExceeded", message: "Job has reached the specified backoff limit" },
				failedPods: [{
					object: failedPod,
					containers: [{ name: "export", init: false, exitCode: 137, reason: "OOMKilled", finishedAt: "2026-06-29T01:08:40Z", previous: false }],
				}],
			},
			gaps: [{ reason: "missing", message: "1 of 2 failed Pods no longer exist. Their exit codes and logs are gone from the cluster." }],
		},
	},
	{ details: details(doneJob, "Complete", "1/1", { succeeded: 1, conditions: [{ type: "Complete", status: "True" }] }) },
	{
		details: details(failedPod, "Failed", "0/2", {
			phase: "Failed",
			containerStatuses: [
				{ name: "uploader", ready: false, restartCount: 0, state: { terminated: { reason: "Completed", exitCode: 0 } } },
				{ name: "export", ready: false, restartCount: 0, state: { terminated: { reason: "OOMKilled", exitCode: 137 } } },
			],
		}),
		storage: noStorage(failedPod),
	},
	link(reports, "Rolling out", "0/2", { replicas: 2 }),
	link(reportsSet, "Scaling", "0/2", { replicas: 2 }),
	link(ref("HorizontalPodAutoscaler", "reports-worker"), "Active", undefined, { currentReplicas: 2, desiredReplicas: 4 }),
	link(inCluster("PersistentVolume", "pv-reports-scratch"), "Bound", undefined, { phase: "Bound" }),
	link(inCluster("StorageClass", "shared-nfs"), "Active"),
	link(ref("Job", "ledger-export-29431240"), "Complete", "1/1", { succeeded: 1, conditions: [{ type: "Complete", status: "True" }] }),
];

const matching = ({ clusterContext, kind, name, namespace }: MockArgs) => workloadDiagnosisPhase() && clusterContext === CLUSTER
	? diagnosisCases.find(({ details: { summary } }) => summary.kind === kind && summary.name === name && summary.namespace === (namespace ?? null))
	: undefined;

export const diagnosisRows = (cluster: string): ResourceSummary[] =>
	workloadDiagnosisPhase() && cluster === CLUSTER ? diagnosisCases.map((item) => item.details.summary) : [];

export const diagnosisDetails = (args: MockArgs): ResourceDetailsFull | undefined => matching(args)?.details;

export const diagnosisStorage = (args: MockArgs): StorageDiagnosis | undefined => matching(args)?.storage;

export function workloadDiagnosis(args: MockArgs): WorkloadDiagnosis {
	const { kind = "", name = "", namespace, clusterContext: cluster = CLUSTER } = args;
	// Other mock objects report no replica counts, so they are read and have nothing to explain.
	if (!workloadDiagnosisPhase()) return { ...shared, cluster, object: { cluster, kind, name, ...(namespace && { namespace }) } };
	const diagnosis = matching(args)?.diagnosis;
	if (!diagnosis) throw { kind: "notFound", message: "No fixture diagnosis" };
	return diagnosis;
}
