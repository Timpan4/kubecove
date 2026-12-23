import type {
	RolloutDiagnosis,
	RolloutEvidence,
	RolloutObjectRef,
	RolloutRevision,
	RolloutState,
} from "./rollout-types";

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
	};
}

/**
 * `rollout-denied` refuses ReplicaSet and Event lists, `rollout-recovered` finishes the
 * rollout, and every other script shows it stuck. Other workloads have no stuck rollout.
 */
export function mockRolloutDiagnosis(
	args: { clusterContext?: string; kind?: string; name?: string; namespace?: string | null },
	script: string,
): RolloutDiagnosis {
	const cluster = args.clusterContext ?? "mock-dev";
	const affected =
		args.namespace === NAMESPACE &&
		((args.kind === "Deployment" && args.name === ROLLOUT_DEPLOYMENT) || (args.kind === "Pod" && args.name === ROLLOUT_POD));
	if (!affected || script === "rollout-recovered") {
		return settled(cluster, args.namespace ?? "", "healthy", "The rollout is complete and every replica is available.");
	}
	const deployment = object(cluster, "apps/v1", "Deployment", ROLLOUT_DEPLOYMENT);
	const newSet = object(cluster, "apps/v1", "ReplicaSet", "operations-crashloop-7f468cd8b8");
	const oldSet = object(cluster, "apps/v1", "ReplicaSet", "operations-5c9d7b6f44");
	const pod = object(cluster, "v1", "Pod", ROLLOUT_POD);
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
	return {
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
				lastExit: denied ? null : "Error (exit 1)",
				registryReason: null,
				evidence: containerStatus,
				affected: 1,
				pods: [pod],
			},
		],
		events: denied ? [] : [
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
	};
}
