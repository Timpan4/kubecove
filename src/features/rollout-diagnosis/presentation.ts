import type {
	RolloutCondition,
	RolloutDiagnosis,
	RolloutEvidence,
	RolloutFailure,
	RolloutObjectRef,
	RolloutRevision,
	RolloutState,
} from "@/lib/rollout-types";
import type { ResourceSummary } from "@/lib/types";

// The GPUI client builds the same text in rust/gpui/src/inspector/rollout/text.rs.

export const REGISTRY_REASON_UNAVAILABLE = "The registry's reason is not available.";

export const ROLLOUT_STATES = {
	healthy: { label: "Healthy", tone: "neutral" },
	progressing: { label: "In progress", tone: "warning" },
	stuck: { label: "Stuck", tone: "error" },
	unavailable: { label: "Unavailable", tone: "error" },
	paused: { label: "Paused", tone: "warning" },
	unknown: { label: "Unknown", tone: "neutral" },
	notApplicable: { label: "Not a rollout", tone: "neutral" },
} satisfies Record<RolloutState, { label: string; tone: "error" | "warning" | "neutral" }>;

/** A Deployment, or a Pod that a Deployment may own. Custom kinds with these names do not count. */
export function hasRollout(resource: ResourceSummary): boolean {
	if (resource.dynamic || !resource.namespace) return false;
	if (resource.kind === "Deployment") return !resource.apiVersion || resource.apiVersion === "apps/v1";
	return resource.kind === "Pod" && (!resource.apiVersion || resource.apiVersion === "v1");
}

/** A settled rollout has nothing to explain. */
export function isSettled(diagnosis: RolloutDiagnosis | undefined): boolean {
	return diagnosis?.state === "healthy" || diagnosis?.state === "notApplicable";
}

export function objectLabel(object: RolloutObjectRef): string {
	return `${object.kind} ${object.name}`;
}

/** Whether both are one live object. A recreated Pod can have the same name, so a known UID has to match. */
export function isSameObject({ kind, name, uid }: ResourceSummary, object: RolloutObjectRef): boolean {
	return object.kind === kind && object.name === name && (!uid || object.uid === uid);
}

export function objectIdentity(object: RolloutObjectRef): string {
	return `${object.cluster} / ${object.namespace} / ${objectLabel(object)}, UID ${object.uid}`;
}

export function evidenceText(evidence: RolloutEvidence): string {
	return `From ${evidence.path} of ${objectLabel(evidence.object)}`;
}

export function resourceFromObject(object: RolloutObjectRef): ResourceSummary {
	return {
		cluster: object.cluster,
		apiVersion: object.apiVersion,
		kind: object.kind,
		namespace: object.namespace,
		name: object.name,
		uid: object.uid,
		health: "unknown",
		age: "",
	};
}

/**
 * The Deployment that a Pod's rollout read confirmed by owner UID. One that only an owner
 * reference names was not read, so it has no replica counts.
 */
export function verifiedOwner({ deployment, replicas }: RolloutDiagnosis): ResourceSummary | null {
	return deployment && replicas ? resourceFromObject(deployment) : null;
}

export function replicasText({ replicas }: RolloutDiagnosis): string | null {
	if (!replicas) return null;
	return `${replicas.available} of ${replicas.desired} available, ${replicas.updated} updated, ${replicas.affected} affected`;
}

export function revisionText(revision: RolloutRevision): string {
	const name = revision.revision === null ? "Revision not recorded" : `Revision ${revision.revision}`;
	return `${name}, ${revision.available} available`;
}

export function imageText({ container, image }: RolloutRevision["images"][number]): string {
	return `${container}: ${image || "image not reported"}`;
}

export function missingRevisionText(diagnosis: RolloutDiagnosis, row: "new" | "lastAvailable"): string {
	if (row === "new") return "Not known";
	const unread = diagnosis.gaps.some((gap) => gap.kind === "ReplicaSet" && gap.status !== "missing");
	return unread
		? "Not known, because not every ReplicaSet could be read."
		: "No other ReplicaSet has available replicas.";
}

export function failureTitle(failure: RolloutFailure): string {
	if (!failure.container) return failure.kind === "notReady" ? "Pod readiness" : "Pod scheduling";
	return `${failure.initContainer ? "Init container" : "Container"} ${failure.container}`;
}

/** The revision row above already names this container's image. */
export function namesNewImage({ newRevision }: RolloutDiagnosis, failure: RolloutFailure): boolean {
	return newRevision?.images.some((image) =>
		image.container === failure.container && image.init === failure.initContainer && image.image === failure.image) ?? false;
}

/** A back-off message holds the image and the registry's reason, which each have their own line. */
export function repeatsImagePull({ kind, message, image, registryReason }: RolloutFailure): boolean {
	if (kind !== "imagePull" || !message) return false;
	return message === `Back-off pulling image "${image}"` || Boolean(registryReason && message.includes(registryReason.message));
}

export function affectedText(failure: RolloutFailure): string {
	return failure.affected === 1 ? "1 Pod affected" : `${failure.affected} Pods affected`;
}

export function conditionText(condition: RolloutCondition): string {
	const state = `Condition ${condition.conditionType} is ${condition.status}`;
	return condition.reason ? `${state}: ${condition.reason}` : state;
}
