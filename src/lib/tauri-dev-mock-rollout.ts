import type {
	RolloutDiagnosis,
	RolloutEvidence,
	RolloutObjectRef,
	RolloutObserved,
	RolloutRevision,
	RolloutState,
} from "./rollout-types";
import { mockHealthAssessment } from "./tauri-dev-mock-data";
import { detailStatusFor } from "./tauri-dev-mock-details";
import type { ResourceDetailsFull } from "./types";

// The crash-looping Pod of the `operations` Deployment. One older replica still serves.
const NAMESPACE = "operations";
export const ROLLOUT_DEPLOYMENT = "operations";
export const ROLLOUT_POD = "operations-crashloop-7f468cd8b8-lab01";
const NEW_IMAGE = "registry.example.test/operations:2.4.0";

function object(cluster: string, apiVersion: string, kind: string, name: string): RolloutObjectRef {
	return { cluster, apiVersion, kind, namespace: NAMESPACE, name, uid: `mock-uid-${name}-${kind.toLowerCase()}` };
}

function settled(cluster: string, namespace: string, state: RolloutState, summary: string): RolloutDiagnosis {
	return {
		cluster,
		namespace,
		state,
		summary,
		health: { state: state === "healthy" ? "healthy" : "notEvaluated", completeness: "complete", winningSources: [], reasons: [summary], evidence: [] },
		deployment: null,
		replicas: null,
		conditions: [],
		newRevision: null,
		lastAvailable: null,
		failures: [],
		events: [],
		gaps: [],
		next: [],
		observed: [],
		unobservedPods: 0,
	};
}

/** The Deployment, its new ReplicaSet and the opened Pod, as each script leaves them. */
function observed(script: string, deployment: RolloutObjectRef, set: RolloutObjectRef, pod: RolloutObjectRef): RolloutObserved[] {
	const images = { field: "images" as const, value: `app: ${NEW_IMAGE}` };
	const revision = { field: "revision" as const, value: "7" };
	const recovered = script === "rollout-recovered";
	const restarted = script === "rollout-restarted" || recovered;
	const replaced = script === "rollout-replaced";
	return [
		{ object: deployment, createdAt: "2026-05-01T08:00:00Z", facts: [{ field: "readiness", value: "1 of 1 ready" }, revision, images] },
		{
			object: set,
			createdAt: "2026-06-18T09:00:00Z",
			facts: [revision, images, { field: "owner", value: `Deployment ${deployment.name} (UID ${deployment.uid})` }],
		},
		{
			object: pod,
			createdAt: replaced ? "2026-06-18T09:20:00Z" : "2026-06-18T09:00:00Z",
			facts: [
				recovered
					? { field: "readiness", value: "Ready", recordedAt: "2026-06-18T09:18:00Z" }
					: { field: "readiness", value: "Not ready (ContainersNotReady)", recordedAt: "2026-06-18T09:00:00Z" },
				{ field: "restarts", value: replaced ? "0" : restarted ? "8" : "7", recordedAt: restarted ? "2026-06-18T09:17:00Z" : "2026-06-18T09:12:00Z" },
				images,
				{ field: "owner", value: `ReplicaSet ${set.name} (UID ${set.uid})` },
			],
		},
	];
}

/**
 * `rollout-denied` refuses ReplicaSet and Event lists, `rollout-recovered` finishes the rollout,
 * `rollout-restarted` restarts the Pod once more, `rollout-replaced` recreates it, `rollout-not-ready`
 * lets it run without becoming ready, and every other script shows it crash looping. Other workloads
 * have no stuck rollout.
 */
export function mockRolloutDiagnosis(
	args: { clusterContext?: string; kind?: string; name?: string; namespace?: string | null },
	script: string,
): RolloutDiagnosis {
	const cluster = args.clusterContext ?? "mock-dev";
	const affected =
		args.namespace === NAMESPACE &&
		((args.kind === "Deployment" && args.name === ROLLOUT_DEPLOYMENT) || (args.kind === "Pod" && args.name === ROLLOUT_POD));
	const deployment = object(cluster, "apps/v1", "Deployment", ROLLOUT_DEPLOYMENT);
	const newSet = object(cluster, "apps/v1", "ReplicaSet", "operations-crashloop-7f468cd8b8");
	const oldSet = object(cluster, "apps/v1", "ReplicaSet", "operations-5c9d7b6f44");
	const original = object(cluster, "v1", "Pod", ROLLOUT_POD);
	const replaced = script === "rollout-replaced";
	const pod = replaced ? { ...original, uid: `${original.uid}-recreated` } : original;
	const seen = observed(script, deployment, newSet, pod);
	if (!affected || script === "rollout-recovered") {
		// A healthy Deployment is one read. Only an opened Pod adds its own chain.
		return {
			...settled(cluster, args.namespace ?? "", "healthy", "The rollout is complete and every replica is available."),
			observed: !affected ? [] : args.kind === "Pod" ? seen : seen.slice(0, 1),
		};
	}
	const revision = (set: RolloutObjectRef, number: number, available: number, image: string): RolloutRevision => ({
		object: set,
		revision: number,
		createdAt: "2026-06-18T09:00:00Z",
		desired: 1,
		ready: available,
		available,
		images: [{ container: "app", image, init: false }],
		evidence: [
			{ source: "ownerReference", object: set, path: "metadata.ownerReferences" },
			{ source: "annotation", object: set, path: "annotation deployment.kubernetes.io/revision" },
		],
	});
	const containerStatus: RolloutEvidence = { source: "containerStatus", object: pod, path: "status.containerStatuses[app].state.waiting" };
	const denied = script === "rollout-denied";
	const reason = denied ? "ImagePullBackOff" : "CrashLoopBackOff";
	const summary = `Revision 7 is stuck: 1 Pod fails with ${reason} in app. 1 of 1 replicas are available.`;
	const diagnosis: RolloutDiagnosis = {
		cluster,
		namespace: NAMESPACE,
		state: "stuck",
		summary,
		health: { state: "degraded", completeness: denied ? "partial" : "complete", winningSources: ["kubernetes"], reasons: [`app: ${reason}`], evidence: [] },
		deployment,
		replicas: {
			desired: 1,
			total: 2,
			updated: 1,
			ready: 1,
			available: 1,
			affected: 1,
			evidence: { source: "status", object: deployment, path: "status.availableReplicas" },
		},
		conditions: [
			{
				conditionType: "Progressing",
				status: "False",
				reason: "ProgressDeadlineExceeded",
				message: `ReplicaSet "${newSet.name}" has timed out progressing.`,
				evidence: { source: "condition", object: deployment, path: "condition Progressing" },
			},
		],
		newRevision: revision(newSet, 7, 0, NEW_IMAGE),
		lastAvailable: denied ? null : revision(oldSet, 6, 1, "registry.example.test/operations:2.3.1"),
		failures: [
			{
				kind: denied ? "imagePull" : "crashLoop",
				reason,
				message: denied
					? `Back-off pulling image "${NEW_IMAGE}"`
					: "back-off 5m0s restarting failed container=app",
				container: "app",
				initContainer: false,
				image: NEW_IMAGE,
				lastExit: denied || replaced ? null : "Error (exit 1)",
				registryReason: null,
				evidence: containerStatus,
				affected: 1,
				pods: [pod],
			},
		],
		// The BackOff Event is about the Pod that was replaced.
		events: denied || replaced ? [] : [
			{
				eventType: "Warning",
				reason: "BackOff",
				message: "Back-off restarting failed container app",
				count: 7,
				lastSeenAt: "2026-06-18T09:12:00Z",
				evidence: { source: "event", object: pod, path: "Event operations-crashloop.17f" },
			},
		],
		gaps: denied ? [
			{ kind: "ReplicaSet", status: "denied", message: "Permission denied to list ReplicaSets in operations." },
			{ kind: "Event", status: "denied", message: "Permission denied to list Events in operations." },
		] : [],
		next: [
			{ object: pod, tab: denied ? "events" : "logs", label: `${denied ? "Events" : "Logs"} of Pod ${ROLLOUT_POD}` },
			...(denied ? [] : [{ object: deployment, tab: "revisions" as const, label: `Compare revisions of Deployment ${ROLLOUT_DEPLOYMENT}` }]),
			{ object: newSet, tab: "details", label: `Details of ReplicaSet ${newSet.name}` },
			{ object: deployment, tab: "details", label: `Details of Deployment ${ROLLOUT_DEPLOYMENT}` },
		],
		// Without the ReplicaSet list, only an opened Pod leads to its own set.
		observed: denied && args.kind === "Deployment" ? seen.slice(0, 1) : seen,
		unobservedPods: 0,
	};
	if (script !== "rollout-not-ready") return diagnosis;
	const [failure] = diagnosis.failures;
	const [event] = diagnosis.events;
	return {
		...diagnosis,
		summary: "Revision 7 is stuck: 1 Pod runs but app is not ready. 1 of 1 replicas are available.",
		health: { ...diagnosis.health, reasons: ["app: ContainersNotReady"] },
		failures: [{
			...failure,
			kind: "notReady",
			reason: "ContainersNotReady",
			message: "containers with unready status: [app]",
			lastExit: null,
			evidence: { source: "condition", object: pod, path: "condition Ready" },
		}],
		events: [{ ...event, reason: "Unhealthy", message: "Readiness probe failed: HTTP probe failed with statuscode: 503" }],
		next: diagnosis.next.map((step) => step.tab === "logs" ? { ...step, tab: "events", label: `Events of Pod ${ROLLOUT_POD}` } : step),
	};
}

/** The Pod's details as the diagnosis under the same script reports it, so the two never disagree. */
export function mockRolloutDetails(details: ResourceDetailsFull, script: string): ResourceDetailsFull {
	const { cluster, kind, name, namespace } = details.summary;
	if (kind !== "Pod" || name !== ROLLOUT_POD || namespace !== NAMESPACE) return details;
	const { observed: seen, failures: [failure] } = mockRolloutDiagnosis({ clusterContext: cluster, kind, name, namespace }, script);
	const pod = seen.find(({ object }) => object.kind === "Pod");
	const fact = (field: "readiness" | "restarts") => pod?.facts.find((item) => item.field === field)?.value;
	const recreated = script === "rollout-replaced" && pod ? { uid: pod.object.uid, createdAt: pod.createdAt ?? undefined } : undefined;
	const summary = {
		...details.summary,
		...recreated,
		restarts: Number(fact("restarts")),
		...(failure && { status: failure.kind === "notReady" ? "Running" : failure.reason }),
		...(fact("readiness") === "Ready" && {
			ready: "1/1", status: "Running", health: "healthy" as const, healthAssessment: mockHealthAssessment("healthy", "healthy"),
		}),
	};
	const metadata = recreated ? { ...details.metadata, uid: recreated.uid, creationTimestamp: recreated.createdAt } : details.metadata;
	return { ...details, summary, metadata, status: { ...details.status, ...detailStatusFor(summary) } };
}
