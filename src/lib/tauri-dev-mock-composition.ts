// Objects of the `workload-diagnosis` shell read phase, with every Details read that describes them.
// The cases below give one object several sections at once (`e2e/parity/scenarios/details-composition.json`).
import type { DeliveryBasis, DeliveryEvidence, DeliveryObjectRef, DeliveryTrace } from "./delivery-types";
import type { RequestPath } from "./request-path-types";
import type { RolloutDiagnosis, RolloutEvidence, RolloutObjectRef, RolloutRevision } from "./rollout-types";
import type { StorageClaimDiagnosis, StorageDiagnosis } from "./storage-diagnosis";
import type { MockArgs } from "./tauri-dev-mock-contract";
import { CLUSTER, clusterObject, details, diagnosisCases, NAMESPACE, noStorage, ref, rows, shared, storageObject, storageOf } from "./tauri-dev-mock-diagnosis";
import { linkedCases } from "./tauri-dev-mock-diagnosis-links";
import { workloadDiagnosisPhase } from "./tauri-dev-mock-shell";
import type { ResourceDetailsFull, ResourceEventSummary, ResourceSummary } from "./types";
import type { WorkloadDiagnosis } from "./workload-diagnosis-types";

export interface MockCase {
	details: ResourceDetailsFull;
	events?: ResourceEventSummary[];
	diagnosis?: WorkloadDiagnosis;
	rollout?: RolloutDiagnosis;
	storage?: StorageDiagnosis;
	delivery?: DeliveryTrace;
	path?: RequestPath;
}

const readAt = shared.readAt;
const SINCE = "2026-06-29T09:12:00Z";
const APPLIED = "3f2a9c1be07d45f6a8c1d2e3f4a5b6c7d8e9f0a1";
const PENDING = "9b7e4d2c81f05a3e6d9c2b1a0f8e7d6c5b4a3921";
const DEADLINE = "ProgressDeadlineExceeded";

const warning = (reason: string, message: string, count: number, source: string): ResourceEventSummary =>
	({ eventType: "Warning", reason, message, count, lastSeen: "1m", lastSeenAt: "2026-06-29T09:24:00Z", source, namespace: NAMESPACE });

const rolloutRef = (object: DeliveryObjectRef): RolloutObjectRef =>
	({ cluster: CLUSTER, apiVersion: object.apiVersion ?? "", kind: object.kind, namespace: NAMESPACE, name: object.name, uid: object.uid ?? "" });

function revision(set: DeliveryObjectRef, number: number, available: number, container: string, image: string): RolloutRevision {
	const object = rolloutRef(set);
	return {
		object, revision: number, createdAt: SINCE, desired: 1, ready: available, available,
		images: [{ container, image, init: false }],
		evidence: [
			{ source: "ownerReference", object, path: "metadata.ownerReferences" },
			{ source: "annotation", object, path: "annotation deployment.kubernetes.io/revision" },
		],
	};
}

/** A rollout whose one new Pod fails with `failure`, past its progress deadline. */
function stuckRollout(
	[deployment, set, pod, oldSet]: DeliveryObjectRef[],
	[number, container, image, oldImage]: [number, string, string, string],
	failure: Pick<RolloutDiagnosis["failures"][number], "kind" | "reason" | "message" | "container" | "image" | "registryReason"> & { evidence: Omit<RolloutEvidence, "object"> },
	event: { reason: string; message: string; count: number },
): RolloutDiagnosis {
	const owner = rolloutRef(deployment);
	const failing = rolloutRef(pod);
	const available = oldSet ? 1 : 0;
	return {
		cluster: CLUSTER, namespace: NAMESPACE, state: "stuck",
		summary: `Revision ${number} is stuck: 1 Pod fails with ${failure.reason}${failure.container ? ` in ${failure.container}` : ""}. ${available} of 1 replicas are available.`,
		health: { state: "degraded", completeness: "complete", winningSources: ["kubernetes"], reasons: [failure.reason], evidence: [] },
		deployment: owner,
		replicas: { desired: 1, total: 1 + available, updated: 1, ready: available, available, affected: 1, evidence: { source: "status", object: owner, path: "status.availableReplicas" } },
		conditions: [{
			conditionType: "Progressing", status: "False", reason: DEADLINE, message: `ReplicaSet "${set.name}" has timed out progressing.`,
			evidence: { source: "condition", object: owner, path: "condition Progressing" },
		}],
		newRevision: revision(set, number, 0, container, image),
		lastAvailable: oldSet ? revision(oldSet, number - 1, 1, container, oldImage) : null,
		failures: [{ ...failure, initContainer: false, lastExit: null, evidence: { ...failure.evidence, object: failing }, affected: 1, pods: [failing] }],
		events: [{ eventType: "Warning", ...event, lastSeenAt: "2026-06-29T09:24:00Z", evidence: { source: "event", object: failing, path: `Event ${pod.name}.17c` } }],
		gaps: [], observed: [], unobservedPods: 0,
		next: [
			{ object: failing, tab: "events", label: `Events of Pod ${pod.name}` },
			{ object: rolloutRef(set), tab: "details", label: `Details of ReplicaSet ${set.name}` },
			{ object: owner, tab: "details", label: `Details of Deployment ${deployment.name}` },
		],
	};
}

const from = (basis: DeliveryBasis) => (object: DeliveryObjectRef, field: string, recordedAt?: string): DeliveryEvidence =>
	({ basis, object, field, ...(recordedAt && { recordedAt }) });
const report = from("controllerReport");
const live = from("liveObservation");
const declared = from("declared");
const argo = (kind: string, name: string): DeliveryObjectRef => ({ cluster: CLUSTER, apiVersion: "argoproj.io/v1alpha1", kind, namespace: "argocd", name });
const appProject = { ...argo("AppProject", "default"), uid: "mock-uid-project-default" };

type Containers = DeliveryTrace["workloads"][number]["pods"][number]["containers"];

/** `target` delivered by the Application named `app`, unless `rest` says otherwise. */
function argoTrace(app: string, target: DeliveryObjectRef, [deployment, set, pod]: DeliveryObjectRef[], containers: Containers, available: string, rest: Partial<DeliveryTrace>, controller: Partial<DeliveryTrace["controllers"][number]> = {}): DeliveryTrace {
	const object = argo("Application", app);
	return {
		cluster: CLUSTER, readAt, target, identity: "verified",
		ownerChain: target.kind === "Pod" ? [set, deployment] : [],
		state: "delivered", summary: "", claimsConflict: false, gaps: [],
		claims: [{ provider: "argo", kind: "Application", name: app, namespace: "argocd", confirmation: "confirmed", evidence: declared(deployment, 'metadata.annotations["argocd.argoproj.io/tracking-id"]') }],
		controllers: [{
			provider: "argo", object, state: "delivered",
			statuses: [{ label: "Sync", value: available === APPLIED ? "Synced" : "OutOfSync", evidence: report(object, "status.sync.status", readAt) }],
			destination: { state: "sameCluster", label: "https://kubernetes.default.svc", namespace: NAMESPACE, evidence: declared(object, "spec.destination.server") },
			sources: [{ label: `https://git.example.test/payments/${app}.git`, path: "overlays/production" }],
			revisions: [
				{ role: "available", value: available, evidence: report(object, "status.sync.revision", readAt) },
				{ role: "applied", value: APPLIED, evidence: report(object, "status.history[0].revision", SINCE) },
			],
			blockers: [], managedBy: [], managedWorkloads: [deployment], gaps: [], ...controller,
		}],
		workloads: [{ object: deployment, templateImages: containers.map(({ image }) => image), pods: [{ object: pod, ready: containers.every(({ ready }) => ready), containers }], podsTruncated: false, rollout: "complete" }],
		...rest,
	};
}

// A Pod that waits for a claim no StorageClass can provision, under a Deployment that is stuck on it.
const importer = ref("Deployment", "ledger-import");
const importerSet = ref("ReplicaSet", "ledger-import-7c8d6f9b5");
const importerPod = ref("Pod", "ledger-import-7c8d6f9b5-m4k7q");
const importerClaim = ref("PersistentVolumeClaim", "ledger-import-data");
const unbound = "0/3 nodes are available: pod has unbound immediate PersistentVolumeClaims. preemption: 0/3 nodes are available: 3 Preemption is not helpful for scheduling.";
const importerCondition = { type: "PodScheduled", status: "False", reason: "Unschedulable", message: unbound, lastTransitionTime: SINCE };
const importerRollout = stuckRollout([importer, importerSet, importerPod], [1, "import", "registry.example.test/ledger-import:1.8.0", ""], {
	kind: "unschedulable", reason: "Unschedulable", message: unbound, container: null, image: null, registryReason: null,
	evidence: { source: "condition", path: "condition PodScheduled" },
}, { reason: "FailedScheduling", message: unbound, count: 6 });
const importerBlocked = "Deployment ledger-import exceeded its progress deadline";
const importerTrace = (target: DeliveryObjectRef) => argoTrace("ledger", target, [importer, importerSet, importerPod], [], APPLIED, {
	state: "failed",
	summary: `Deployment ledger-import has no ready containers. Application ledger last applied 3f2a9c1. ${importerBlocked}.`,
	workloads: [{ object: importer, templateImages: ["registry.example.test/ledger-import:1.8.0"], pods: [{ object: importerPod, ready: false, containers: [] }], podsTruncated: false, rollout: "failed" }],
}, { blockers: [{ kind: "rollout", intentional: false, message: importerBlocked, evidence: [live(importer, "status.conditions[Progressing]")], inspect: importer }] });
const importerStorage: StorageClaimDiagnosis = {
	claim: { object: storageObject(importerClaim), state: "read" }, phase: "Pending", binding: "unbound",
	findings: [{
		severity: "error", title: "The StorageClass does not exist", next: null,
		detail: "No StorageClass named fast-nvme exists, so nothing can provision a volume. Only an existing PersistentVolume with that class name can bind.",
	}],
	configured: rows([["Requested", "50Gi"], ["Access modes", "ReadWriteOnce"], ["Volume mode", "Filesystem"], ["StorageClass", "fast-nvme"], ["Volume name", "Not set"]]),
	observed: rows([["Phase", "Pending"], ["Actual capacity", "Not reported"], ["Actual access modes", "Not reported"]]),
	unknown: [], volume: null, storageClass: { object: clusterObject("StorageClass", "fast-nvme"), state: "missing" },
	consumers: [{ object: storageObject(importerPod), phase: "Pending", node: null, volumes: ["data"], ephemeral: false }], consumersState: "read",
	events: [],
};

// A bad image tag whose fix waits for an Argo CD sync window.
const renderer = ref("Deployment", "invoice-renderer");
const rendererSet = ref("ReplicaSet", "invoice-renderer-6b7f9c4d8");
const rendererPod = ref("Pod", "invoice-renderer-6b7f9c4d8-z2xkp");
const rendererImage = "registry.example.test/invoice-renderer:3.2.0";
// The Pod of the previous revision still serves, as the rollout reports.
const servingRendererPod = ref("Pod", "invoice-renderer-58d4b7c6f-p6d9w");
const servingRendererImage = "registry.example.test/invoice-renderer:3.1.4";
const backOff = `Back-off pulling image "${rendererImage}"`;
const notFound = `Failed to pull image "${rendererImage}": rpc error: code = NotFound desc = manifest unknown`;
const rendererRollout = stuckRollout([renderer, rendererSet, rendererPod, ref("ReplicaSet", "invoice-renderer-58d4b7c6f")], [12, "renderer", rendererImage, servingRendererImage], {
	kind: "imagePull", reason: "ImagePullBackOff", message: backOff, container: "renderer", image: rendererImage,
	registryReason: { message: notFound, evidence: { source: "event", object: rolloutRef(rendererPod), path: `Event ${rendererPod.name}.17b` } },
	evidence: { source: "containerStatus", path: "status.containerStatuses[renderer].state.waiting" },
}, { reason: "BackOff", message: backOff, count: 9 });
const hold = "Project default denies automated sync: deny window 0 (0 6 * * 1-5, lasts 12h, UTC) is active. A manual sync is allowed";
const rendererTrace = (target: DeliveryObjectRef) => argoTrace("invoices", target, [renderer, rendererSet, rendererPod], [{ name: "renderer", image: rendererImage, ready: false, reason: "ImagePullBackOff" }], PENDING, {
	state: "held",
	summary: `Deployment invoice-renderer runs ${servingRendererImage}. Application invoices last applied 3f2a9c1. 9b7e4d2 is available. ${hold}.`,
	workloads: [{ object: renderer, templateImages: [rendererImage], pods: [{ object: rendererPod, ready: false, containers: [{ name: "renderer", image: rendererImage, ready: false, reason: "ImagePullBackOff" }] }, { object: servingRendererPod, ready: true, revision: "previous", containers: [{ name: "renderer", image: servingRendererImage, ready: true }] }], podsTruncated: false, rollout: "failed" }],
}, { state: "held", blockers: [{ kind: "syncWindow", intentional: true, message: hold, evidence: [from("inferred")(appProject, "spec.syncWindows[0]")], inspect: appProject, nextEligibleAt: "2026-06-29T18:00:00Z" }] });

// A healthy Pod: delivered, rolled out, with a bound claim.
const api = ref("Deployment", "ledger-api");
const apiSet = ref("ReplicaSet", "ledger-api-5f6d7c8b9");
const apiPod = ref("Pod", "ledger-api-5f6d7c8b9-h8wnd");
const apiImage = "registry.example.test/ledger-api:5.0.2";
const apiClaim = ref("PersistentVolumeClaim", "ledger-api-cache");
const apiStorage: StorageClaimDiagnosis = {
	claim: { object: storageObject(apiClaim), state: "read" }, phase: "Bound", binding: "verified", findings: [],
	configured: rows([["Requested", "5Gi"], ["Access modes", "ReadWriteOnce"], ["Volume mode", "Filesystem"], ["StorageClass", "local-path"], ["Volume name", "pv-ledger-api-cache"]]),
	observed: rows([["Phase", "Bound"], ["Actual capacity", "5Gi"], ["Actual access modes", "ReadWriteOnce"], ["Volume phase", "Bound"]]),
	unknown: [], volume: { object: clusterObject("PersistentVolume", "pv-ledger-api-cache"), state: "read" },
	storageClass: { object: clusterObject("StorageClass", "local-path"), state: "read" },
	consumers: [{ object: storageObject(apiPod), phase: "Running", node: "worker-a", volumes: ["cache"], ephemeral: false }], consumersState: "read", events: [],
};

// A Service whose only Pod is not ready.
const gateway = ref("Service", "ledger-gateway");
const gatewayPod = { apiVersion: "v1", kind: "Pod", namespace: NAMESPACE, name: "ledger-gateway-6f7c9d5b8-q5t2v", uid: "mock-ledger-gateway-pod", detail: "Ready is False, ContainersNotReady, containers with unready status: [gateway]" };

// A CronJob whose latest Job still retries: its container restarted, so the failure is in the previous run.
const exporter = ref("CronJob", "ledger-export");
const exporterJob = ref("Job", "ledger-export-29431300");
const exporterDone = ref("Job", "ledger-export-29431240");
const exporterPod = ref("Pod", "ledger-export-29431300-c9v6d");

const conditions = (ready: "True" | "False", reason?: string) => ["PodScheduled", "Initialized", "ContainersReady", "Ready"].map((type, index) =>
	({ type, status: index < 2 ? "True" : ready, lastTransitionTime: SINCE, ...(index >= 2 && reason && { reason, message: "containers with unready status: [renderer]" }) }));
const deploymentConditions = (set: DeliveryObjectRef) => [
	{ type: "Available", status: "False", reason: "MinimumReplicasUnavailable", message: "Deployment does not have minimum availability.", lastTransitionTime: SINCE },
	{ type: "Progressing", status: "False", reason: DEADLINE, message: `ReplicaSet "${set.name}" has timed out progressing.`, lastTransitionTime: SINCE },
];

const compositionCases: MockCase[] = [
	{
		details: details(importerPod, "Pending", "0/1", { phase: "Pending", conditions: [importerCondition] }),
		events: [warning("FailedScheduling", unbound, 6, "default-scheduler")],
		diagnosis: {
			...shared, object: importerPod, owners: [importerSet, importer], autoscalers: [],
			scheduling: {
				condition: { conditionType: "PodScheduled", status: "False", reason: "Unschedulable", message: unbound, lastTransitionAt: SINCE },
				events: [{ name: `${importerPod.name}.17c`, reason: "FailedScheduling", message: unbound, count: 6, lastSeenAt: "2026-06-29T09:24:00Z", source: "default-scheduler" }],
				requests: [{ resource: "cpu", amount: "500m", basis: "containers" }], constraints: [],
				claims: [{ object: importerClaim, phase: "Pending" }],
			},
			gaps: [{ reason: "denied", message: "Nodes: you have no permission." }],
		},
		rollout: importerRollout, storage: storageOf(importerPod, importerStorage), delivery: importerTrace(importerPod),
	},
	{ details: details(importerClaim, "Pending", undefined, { phase: "Pending" }), storage: storageOf(importerClaim, importerStorage) },
	{ details: details(importer, "Rolling out", "0/1", { replicas: 1, conditions: deploymentConditions(importerSet) }), events: [], rollout: importerRollout, delivery: importerTrace(importer) },
	{ details: details(renderer, "Rolling out", "1/1", { replicas: 2, conditions: deploymentConditions(rendererSet).slice(1) }), events: [], rollout: rendererRollout, delivery: rendererTrace(renderer) },
	{
		details: details(rendererPod, "ImagePullBackOff", "0/1", {
			phase: "Pending", conditions: conditions("False", "ContainersNotReady"),
			containerStatuses: [{ name: "renderer", image: rendererImage, ready: false, restartCount: 0, state: { waiting: { reason: "ImagePullBackOff", message: backOff } } }],
		}),
		events: [warning("BackOff", backOff, 9, "kubelet"), warning("Failed", notFound, 4, "kubelet")],
		rollout: rendererRollout, storage: noStorage(rendererPod), delivery: rendererTrace(rendererPod),
	},
	{
		details: details(apiPod, "Running", "1/1", {
			phase: "Running", conditions: conditions("True"),
			containerStatuses: [{ name: "api", image: apiImage, ready: true, restartCount: 0, state: { running: { startedAt: SINCE } } }],
		}),
		events: [], storage: storageOf(apiPod, apiStorage),
		delivery: argoTrace("ledger", apiPod, [api, apiSet, apiPod], [{ name: "api", image: apiImage, imageId: `sha256:${"4e1f9ac2".repeat(8)}`, ready: true }], APPLIED,
			{ summary: `Deployment ledger-api runs ${apiImage}. Application ledger last applied 3f2a9c1.` }),
	},
	{ details: details(apiClaim, "Bound", undefined, { phase: "Bound" }), storage: storageOf(apiClaim, apiStorage) },
	{
		details: details(gateway, "ClusterIP", undefined, { loadBalancer: {} }), events: [],
		path: {
			clusterContext: CLUSTER, kind: "Service", namespace: NAMESPACE, name: gateway.name, uid: gateway.uid ?? null, readAt, routes: [], omittedRoutes: 0, omittedServices: 0,
			services: [{
				service: { apiVersion: "v1", kind: "Service", namespace: NAMESPACE, name: gateway.name, uid: gateway.uid ?? null, detail: null },
				serviceType: "ClusterIP", note: null, summary: `The path to Service ${NAMESPACE}/${gateway.name} breaks.`,
				findings: [{ code: "noReadyPod", severity: "break", next: gatewayPod, message: `None of the 1 matched Pods is ready. ${gatewayPod.name}: ${gatewayPod.detail}.` }],
				steps: [
					{ label: "Selector", value: "app=ledger-gateway", objects: [], omitted: 0 },
					{ label: "Pods", value: "1 matched, 0 ready", objects: [gatewayPod], omitted: 0 },
					{ label: "Port http", value: "80/TCP to targetPort 8080: 8080 on 1 Pod. EndpointSlices publish 8080", objects: [], omitted: 0 },
					{ label: "Endpoints", value: "0 ready, 0 serving, 0 terminating", objects: [], omitted: 0 },
				],
			}],
		},
	},
	{
		details: details(exporter, "Suspended", undefined, { lastScheduleTime: "2026-06-29T08:20:00Z" }), events: [],
		diagnosis: {
			...shared, object: exporter,
			cronJob: {
				schedule: "20 * * * *", suspended: true, lastScheduleAt: "2026-06-29T08:20:00Z", lastSuccessAt: "2026-06-29T07:21:00Z", olderRuns: 1,
				runs: [
					{ object: exporterJob, state: "running", failed: 1, startedAt: "2026-06-29T08:20:00Z" },
					{ object: exporterDone, state: "complete", failed: 0, startedAt: "2026-06-29T07:20:00Z", finishedAt: "2026-06-29T07:21:00Z" },
				],
			},
		},
	},
	{
		details: details(exporterJob, "Running", "0/1", { active: 1, failed: 1 }), events: [],
		diagnosis: {
			...shared, object: exporterJob, owners: [exporter],
			job: {
				state: "running", failed: 1, succeeded: 0, active: 1, completions: 1, backoffLimit: 6,
				failedPods: [{ object: exporterPod, containers: [{ name: "export", init: false, exitCode: 2, reason: "Error", finishedAt: "2026-06-29T09:20:10Z", previous: true }] }],
			},
			gaps: [{ reason: "missing", message: "1 of 1 failed Pods no longer exist. Their exit codes and logs are gone from the cluster." }],
		},
	},
	{
		details: details(exporterPod, "Running", "2/2", {
			phase: "Running", conditions: conditions("True").slice(0, 2),
			containerStatuses: [
				{ name: "uploader", ready: true, restartCount: 0, state: { running: { startedAt: SINCE } } },
				{ name: "export", ready: true, restartCount: 3, state: { running: { startedAt: "2026-06-29T09:21:00Z" } }, lastState: { terminated: { reason: "Error", exitCode: 2, finishedAt: "2026-06-29T09:20:10Z" } } },
			],
		}),
		events: [], storage: noStorage(exporterPod),
	},
];

export const mockCases: MockCase[] = [...diagnosisCases, ...compositionCases, ...linkedCases];

export const mockCase = ({ clusterContext, kind, name, namespace }: MockArgs): MockCase | undefined => workloadDiagnosisPhase() && clusterContext === CLUSTER
	? mockCases.find(({ details: { summary } }) => summary.kind === kind && summary.name === name && summary.namespace === (namespace ?? null))
	: undefined;

export const mockCaseRows = (cluster: string): ResourceSummary[] =>
	workloadDiagnosisPhase() && cluster === CLUSTER ? mockCases.map((item) => item.details.summary) : [];

export function workloadDiagnosis(args: MockArgs): WorkloadDiagnosis {
	const { kind = "", name = "", namespace, clusterContext: cluster = CLUSTER } = args;
	// Other mock objects report no replica counts, so they are read and have nothing to explain.
	if (!workloadDiagnosisPhase()) return { ...shared, cluster, object: { cluster, kind, name, ...(namespace && { namespace }) } };
	const diagnosis = mockCase(args)?.diagnosis;
	if (!diagnosis) throw { kind: "notFound", message: "No fixture diagnosis" };
	return diagnosis;
}
