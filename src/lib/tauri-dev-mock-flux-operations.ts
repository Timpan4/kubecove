import type { DeliveryClaim, DeliveryEvidence, DeliveryObjectRef, DeliveryRevision, DeliveryWorkload } from "./delivery-types";
import type {
	FluxOperationAvailability,
	FluxOperationKind,
	FluxOperationPreview,
	FluxOperationRequest,
	FluxOperationResult,
	FluxOperationState,
	FluxOperationTarget,
	FluxReleaseSettings,
} from "./flux-operations-types";
import type { RecoveryReport, RecoveryRequest, RecoverySnapshot, RecoveryStage, RecoveryStageKind, RecoveryStageState, RecoveryTarget, RecoveryVerdict } from "./recovery-types";
import type { MockArgs } from "./tauri-dev-mock-contract";
import { now } from "./tauri-dev-mock-data";
import type { ResourceDetailsFull } from "./types";

// Reviewed Flux operations and what Flux did with them (`e2e/parity/scenarios/flux-operations.json`).
// Texts read as `commands/flux/operations` and `commands/recovery` write them.

export const FLUX_OPERATION_STATES = [
	"base",
	/** Flux reconciles the object, and its controller does not answer until a scenario says so. */
	"active",
	"suspended",
	"denied",
	/** The object, or the permission, changes after the review. */
	"changed-after-review",
	"denied-after-review",
	/** The next submission is sent and its answer is lost. */
	"lost-answer",
	/** The state before the write cannot be read, so its result cannot be followed. */
	"no-baseline",
	/** The controller handles the last request, or a later request replaces it. */
	"handled",
	"superseded",
] as const;
export type FluxOperationMockState = (typeof FLUX_OPERATION_STATES)[number];

export const FLUX_REQUEST_TOKEN = "2026-06-29T10:00:00.123456789Z";
const SUBMITTED_AT = "2026-06-29T10:00:04.512Z";
const AVAILABLE = "main@sha1:82ca371d5e6f70819a2b3c4d5e6f708192a3b4c5";
const APPLIED = "main@sha1:6f2d1c8a4b3e5d7f9081a2b3c4d5e6f708192a3b";
const CHART_AVAILABLE = "1.4.3";
const CHART_APPLIED = "1.4.2";
const RECORDED = "2026-06-29T09:30:00Z";

const PLURALS = new Map([
	["Kustomization", "kustomizations.kustomize.toolkit.fluxcd.io"],
	["HelmRelease", "helmreleases.helm.toolkit.fluxcd.io"],
	["GitRepository", "gitrepositories.source.toolkit.fluxcd.io"],
	["OCIRepository", "ocirepositories.source.toolkit.fluxcd.io"],
	["HelmRepository", "helmrepositories.source.toolkit.fluxcd.io"],
	["HelmChart", "helmcharts.source.toolkit.fluxcd.io"],
	["Bucket", "buckets.source.toolkit.fluxcd.io"],
]);
const OPERATIONS: FluxOperationKind[] = ["reconcile", "suspend", "resume"];

let state: FluxOperationMockState = "base";
let suspended = false;
let allowed = true;
let controller: "offline" | "handled" | "superseded" = "handled";
/** What the next submission meets, besides an unchanged object. */
let refusal: "changed" | "denied" | null = null;
let loseAnswer = false;
let noBaseline = false;
let submissions = 0;
let sequence = 0;
let pending: FluxOperationPreview | null = null;
/** The last review that was submitted. */
let used: string | undefined;
/** The answer of the last submission was lost, and no controller has handled it since. */
let lost = false;

export function configureFluxOperations(next: FluxOperationMockState): void {
	state = next;
	switch (next) {
		case "base":
		case "active":
		case "suspended":
		case "denied":
			suspended = next === "suspended";
			allowed = next !== "denied";
			controller = next === "base" ? "handled" : "offline";
			refusal = null;
			loseAnswer = false;
			noBaseline = false;
			lost = false;
			submissions = 0;
			pending = null;
			break;
		case "changed-after-review": refusal = "changed"; break;
		case "denied-after-review": refusal = "denied"; break;
		case "lost-answer": loseAnswer = true; break;
		case "no-baseline": noBaseline = true; break;
		case "handled":
		case "superseded":
			controller = next;
			lost = false;
			break;
	}
}

/** Requests that reached Kubernetes since the last setup, for scenarios that must send none or one. */
export const fluxOperationSubmissions = () => submissions;

const title = ({ kind, namespace, name }: Pick<FluxOperationTarget, "kind" | "namespace" | "name">) => `${kind} ${namespace}/${name}`;
const isSource = (kind: string) => kind !== "Kustomization" && kind !== "HelmRelease";
const required = (kind: string) => `patch ${PLURALS.get(kind)}`;
const validation = (message: string) => ({ kind: "validation", message });

/** The UID a details read reports for an object with operations. Other scenarios keep the shared rows. */
export function withFluxOperationIdentity(details: ResourceDetailsFull): ResourceDetailsFull {
	const { apiVersion, kind, namespace, name } = details.summary;
	if (state === "base" || !namespace || !apiVersion?.includes(".toolkit.fluxcd.io/")) return details;
	return { ...details, summary: { ...details.summary, uid: fluxOperationUid(kind, name) } };
}
export const fluxOperationUid = (kind: string, name: string) => `mock-uid-flux-${kind.toLowerCase()}-${name}`;

function blockedReason(target: FluxOperationTarget, operation: FluxOperationKind): string | undefined {
	const who = title(target);
	switch (operation) {
		case "suspend": return suspended ? `${who} is already suspended.` : undefined;
		case "resume": return suspended ? undefined : `${who} is not suspended.`;
		case "reconcile": return suspended ? `${who} is suspended, so a reconcile request does nothing. Resume it first.` : undefined;
	}
}

function availability(target: FluxOperationTarget, operation: FluxOperationKind): FluxOperationAvailability {
	const requiredPermission = required(target.kind);
	const blocked = blockedReason(target, operation);
	return {
		operation,
		available: allowed && !blocked,
		...(blocked && { blockedReason: blocked }),
		permission: { allowed, reason: allowed ? "Allowed" : `Kubernetes denied ${requiredPermission}.`, requiredPermission },
	};
}

export function fluxOperationStateMock(target: FluxOperationTarget): FluxOperationState {
	if (target.apiVersion.startsWith("image.")) {
		return { target, suspended: false, unsupportedReason: "KubeCove has no operations for Flux image objects, because image automation can commit to Git.", operations: [] };
	}
	if (target.apiVersion.startsWith("notification.")) {
		return { target, suspended: false, unsupportedReason: "KubeCove has no operations for Flux notification objects.", operations: [] };
	}
	return { target, resourceVersion: "41", suspended, operations: OPERATIONS.map((operation) => availability(target, operation)) };
}

const EFFECTS = {
	reconcile: (who: string, source: boolean) => source
		? `Ask Flux to fetch ${who} now. Objects that use it reconcile when a new artifact is found.`
		: `Ask Flux to reconcile ${who} now, with the artifact its source already has. The source is not fetched again.`,
	suspend: (who: string, source: boolean) => source
		? `Stop Flux from fetching ${who} until it is resumed. Objects that use it keep the last artifact.`
		: `Stop Flux from reconciling ${who} until it is resumed. What it already applied keeps running.`,
	resume: (who: string, source: boolean) => source
		? `Let Flux fetch ${who} again, and ask it to start now.`
		: `Let Flux reconcile ${who} again, and ask it to start now.`,
};

const RELEASE: FluxReleaseSettings = {
	install: { retries: 3, remediation: "uninstall", remediateLastFailure: false },
	upgrade: { strategy: "RemediateOnFailure", retries: 3, remediation: "rollback", remediateLastFailure: true },
	driftDetection: "enabled",
	installFailures: 0,
	upgradeFailures: 4,
};

/** What the review reads from the object's own spec and status, by kind. */
function facts(cluster: string, target: FluxOperationTarget) {
	const own: DeliveryObjectRef = { cluster, apiVersion: target.apiVersion, kind: target.kind, namespace: target.namespace, name: target.name, uid: target.uid };
	const ref = (apiVersion: string, kind: string, name: string): DeliveryObjectRef => ({ cluster, apiVersion, kind, namespace: "flux-system", name });
	const infrastructure = ref("kustomize.toolkit.fluxcd.io/v1", "Kustomization", "infrastructure");
	const evidence = (basis: DeliveryEvidence["basis"], object: DeliveryObjectRef, field: string, recordedAt?: string): DeliveryEvidence => ({ basis, object, field, ...(recordedAt && { recordedAt }) });
	const revisions = (source: DeliveryObjectRef, configured: string, available: string, applied: string): DeliveryRevision[] => [
		{ role: "configured", value: configured, sourceIndex: 0, evidence: evidence("declared", source, "spec") },
		{ role: "available", value: available, sourceIndex: 0, evidence: evidence("controllerReport", source, "status.artifact.revision", RECORDED) },
		{ role: "applied", value: applied, sourceIndex: 0, evidence: evidence("controllerReport", own, "status") },
	];
	const parent: DeliveryClaim = {
		provider: "flux", kind: "Kustomization", name: "platform", namespace: "flux-system", confirmation: "unknown",
		evidence: evidence("declared", own, 'metadata.labels["kustomize.toolkit.fluxcd.io/name"]'),
	};
	if (target.kind === "Kustomization") {
		const repository = ref("source.toolkit.fluxcd.io/v1", "GitRepository", "platform");
		return {
			owners: [], dependencies: [infrastructure], intended: AVAILABLE, applied: APPLIED,
			sources: [{ label: "https://git.example.test/platform/fleet.git", path: "./clusters/production", object: repository }],
			revisions: revisions(repository, "main", AVAILABLE, APPLIED),
		};
	}
	if (target.kind === "HelmRelease") {
		const chart = ref("source.toolkit.fluxcd.io/v1", "HelmChart", "flux-system-metrics-gateway");
		return {
			owners: [parent], dependencies: [infrastructure], intended: CHART_AVAILABLE, applied: CHART_APPLIED, release: RELEASE,
			sources: [{ label: "metrics-gateway", object: chart }],
			revisions: revisions(chart, "1.4.x", CHART_AVAILABLE, CHART_APPLIED),
		};
	}
	return {
		owners: [], dependencies: [], sources: [], revisions: [],
		consumers: { objects: [ref("kustomize.toolkit.fluxcd.io/v1", "Kustomization", "platform"), infrastructure], total: 2, complete: true },
	};
}

export function fluxOperationPreviewMock({ target, operation }: FluxOperationRequest): FluxOperationPreview {
	const row = fluxOperationStateMock(target).operations.find((candidate) => candidate.operation === operation);
	if (!row) throw { kind: "unsupportedOperation", message: `${operation} is not available for ${target.kind}.` };
	if (row.blockedReason) throw validation(row.blockedReason);
	if (!row.permission.allowed) throw { kind: "forbidden", message: row.permission.reason };
	const who = title(target);
	const source = isSource(target.kind);
	const { intended, applied, owners, ...read } = facts(target.clusterContext, target);
	const requested = { field: 'metadata.annotations["reconcile.fluxcd.io/requestedAt"]', after: FLUX_REQUEST_TOKEN };
	const holds = operation === "suspend" || operation === "resume";
	const recoveryTarget: RecoveryTarget = { apiVersion: target.apiVersion, kind: target.kind, namespace: target.namespace, name: target.name, uid: target.uid };
	const base = {
		reviewId: `mock-flux-review-${++sequence}`,
		target, operation, resourceVersion: "41", owners, ...read, blockers: [], gaps: [],
	};
	const observed = { target: recoveryTarget, requestToken: FLUX_REQUEST_TOKEN, intendedRevisions: intended ? [intended] : [] };
	const action = { reconcile: "fluxReconcile", suspend: "fluxSuspend", resume: "fluxResume" } as const;
	const preview: FluxOperationPreview = {
		...base,
		effect: EFFECTS[operation](who, source),
		changes: operation === "reconcile" ? [requested]
			: operation === "suspend" ? [{ field: "spec.suspend", after: "true" }]
				: [{ field: "spec.suspend", before: "true", after: "false" }, requested],
		warnings: [
			...(holds ? owners.map((owner) => `Flux ${owner.kind} ${owner.namespace}/${owner.name} manages this object. If its source sets spec.suspend, it writes that value back. Change it there to keep it.`) : []),
			...(operation === "resume" && target.kind === "HelmRelease" ? ["Resuming also clears the failure counts, so Flux retries the release."] : []),
			...(operation === "suspend" && !source ? [`If ${who} is deleted while it is suspended, Flux leaves what it applied in the cluster.`] : []),
		],
		...(suspended && { queuedChange: source
			? { state: "unknown", message: "Flux does not check a suspended source, so it is unknown whether a newer revision exists." }
			: { state: "waiting", message: `Revision ${intended} waits. The last applied revision is ${applied}.` } }),
		observation: operation === "suspend"
			? { target: recoveryTarget, action: action.suspend, intendedRevisions: [] }
			: { ...observed, action: action[operation] },
	};
	pending = preview;
	return preview;
}

export function executeFluxOperationMock(reviewId: string | undefined): FluxOperationResult {
	if (reviewId && reviewId === used) throw { kind: "confirmationRequired", message: "This review was already submitted, so its result is not known here. Check the object before you start a new review." };
	const review = pending;
	pending = null;
	if (!review || review.reviewId !== reviewId) throw { kind: "confirmationRequired", message: "Nothing was written. Flux operation review is missing, superseded, or already used" };
	used = reviewId;
	const refused = refusal;
	refusal = null;
	if (refused === "changed") throw validation(`Nothing was written. ${title(review.target)} changed since the review. Review the operation again.`);
	if (refused === "denied") {
		allowed = false;
		throw { kind: "forbidden", message: `Nothing was written. Kubernetes denied ${required(review.target.kind)}.` };
	}
	submissions += 1;
	const answer = { target: review.target, operation: review.operation, submittedAt: SUBMITTED_AT, observation: review.observation };
	if (loseAnswer) {
		loseAnswer = false;
		lost = true;
		return { ...answer, submission: "unconfirmed", message: "The answer from Kubernetes was lost, so the request may or may not be stored. KubeCove does not send it again. Check the object before you start a new review." };
	}
	if (review.operation === "suspend") suspended = true;
	if (review.operation === "resume") suspended = false;
	return { ...answer, submission: "accepted", message: "Kubernetes stored the request. This does not show that Flux acted on it." };
}

const controllerRef = (cluster: string, target: RecoveryTarget): DeliveryObjectRef => ({ cluster, ...target });

function gateway(cluster: string, recovered: boolean): DeliveryWorkload {
	const image = recovered ? "example/metrics-gateway:0.9.1" : "example/metrics-gateway:0.9.0";
	return {
		object: { cluster, apiVersion: "apps/v1", kind: "Deployment", namespace: "platform", name: "metrics-gateway", uid: "mock-uid-metrics-gateway" },
		templateImages: [image],
		pods: ["a", "b"].map((suffix) => ({
			object: { cluster, apiVersion: "v1", kind: "Pod", namespace: "platform", name: `metrics-gateway-${suffix}`, uid: `mock-uid-metrics-gateway-${suffix}` },
			ready: recovered,
			revision: "current",
			containers: [{ name: "gateway", image, reportedImage: image, ready: recovered, ...(!recovered && { reason: "CrashLoopBackOff" }) }],
		})),
		podsTruncated: false,
		rollout: recovered ? "complete" : "failed",
	};
}

export function fluxRecoverySnapshotMock(cluster: string, target: RecoveryTarget): RecoverySnapshot {
	if (noBaseline) throw { kind: "forbidden", message: "Kubernetes denied list pods." };
	return {
		readAt: now, provider: "flux", controller: controllerRef(cluster, target), resourceVersion: "41", generation: 3, observedGeneration: 3,
		// Ready was already true, and it belongs to this earlier request.
		operation: { id: "2026-06-28T08:00:00.000000001Z", phase: "True" },
		appliedRevisions: isSource(target.kind) ? [] : [target.kind === "HelmRelease" ? CHART_APPLIED : APPLIED],
		workloads: isSource(target.kind) ? [] : [{ object: gateway(cluster, false).object, generation: 7, templateImages: ["example/metrics-gateway:0.9.0"], podUids: ["mock-uid-metrics-gateway-old"] }],
		gaps: [],
	};
}

type StageText = [state: RecoveryStageState, message: string];
const KINDS = ["accepted", "acknowledged", "finished", "revision", "workload"] as const satisfies readonly RecoveryStageKind[];

function report(controllerObject: DeliveryObjectRef, verdict: RecoveryVerdict, summary: string, texts: StageText[], workloads: DeliveryWorkload[]): RecoveryReport {
	const stages = KINDS.map((kind, index): RecoveryStage => {
		const [stageState, message] = texts[index] ?? ["notApplicable", "This operation has no such stage."];
		return { kind, state: stageState, message, evidence: [] };
	});
	return { readAt: now, controller: controllerObject, verdict, summary, stages, workloads, gaps: [] };
}

export function fluxRecoveryReportMock(cluster: string, { target, action, requestToken }: RecoveryRequest): RecoveryReport {
	const own = controllerRef(cluster, target);
	const who = title(target);
	const source = isSource(target.kind);
	const unsettled: StageText = ["unknown", "The stage before it does not establish this."];
	const noRevision: StageText = ["notApplicable", "Suspending delivers nothing."];
	const noWorkload: StageText = ["notApplicable", "A Flux source only provides content, so no workload is judged."];
	const gone = `${who} does not carry this request, so whether it was stored is not known.`;
	const ready = gateway(cluster, controller === "handled");
	const workloads = source ? [] : [ready];
	const missing = action === "fluxSuspend" || action === "fluxResume" ? `The spec of ${who} has not changed since the request was sent.` : gone;
	if (lost) {
		const answer = report(own, "unknown", missing, [["unknown", missing], unsettled, unsettled, unsettled, source ? noWorkload : unsettled], workloads);
		// The object was read, which ends the wait for a request that can no longer arrive.
		const evidence: DeliveryEvidence = { basis: "controllerReport", object: own, field: "metadata" };
		return { ...answer, stages: answer.stages.map((stage) => (stage.kind === "accepted" ? { ...stage, evidence: [evidence] } : stage)) };
	}
	if (action === "fluxSuspend") {
		const done = `${who} is suspended, so Flux starts no new reconcile of it.`;
		if (controller === "handled") return report(own, "completed", done, [["confirmed", `${who} is set to be suspended.`], ["confirmed", "Flux observed the suspended spec."], ["confirmed", done], noRevision, noRevision], []);
		const waiting = "Flux has not observed the suspended spec.";
		return report(own, "inProgress", waiting, [["confirmed", `${who} is set to be suspended.`], ["waiting", waiting], ["confirmed", done], noRevision, noRevision], []);
	}
	if (controller === "superseded") {
		const later = "A later request replaced this one, so its result can no longer be observed.";
		return report(own, "superseded", later, [["confirmed", `Kubernetes stored the request, and ${who} no longer carries it.`], ["superseded", later], unsettled, unsettled, source ? noWorkload : unsettled], workloads);
	}
	const stored: StageText = action === "fluxResume" ? ["confirmed", `${who} is no longer suspended.`] : ["confirmed", `The request is stored on ${who}.`];
	if (controller === "offline") {
		const waiting = action === "fluxResume"
			? "Flux has not observed the resumed spec, and an earlier Ready status does not count."
			: "Flux has not handled this request, and an earlier Ready status does not count.";
		const later: StageText = ["waiting", "This waits for the stage before it."];
		return report(own, "inProgress", waiting, [stored, ["waiting", waiting], later, later, source ? noWorkload : ["waiting", "Deployment platform/metrics-gateway is judged once the operation finishes."]], workloads);
	}
	if (!requestToken) throw validation("A Flux request needs its token.");
	const acknowledged: StageText = ["confirmed", action === "fluxResume" ? "Flux observed the resumed spec." : "Flux handled this request."];
	const finished = `${who} is Ready for this request.`;
	if (source) {
		const fetched = `${who} reports main@sha1:82ca371d5e6f applied, and the review named no revision to compare.`;
		return report(own, "completed", fetched, [stored, acknowledged, ["confirmed", finished], ["confirmed", fetched], noWorkload], []);
	}
	const applied = `${who} reports ${target.kind === "HelmRelease" ? CHART_AVAILABLE : "main@sha1:82ca371d5e6f"} applied.`;
	const rolled = "Deployment platform/metrics-gateway rolled out, and its 2 Pods are ready.";
	return report(own, "recovered", rolled, [stored, acknowledged, ["confirmed", finished], ["confirmed", applied], ["confirmed", rolled]], workloads);
}

interface FluxOperationArgs {
	clusterContext?: string;
	request?: object;
	confirmation?: { reviewId?: string };
	target?: object;
}

export const fluxOperationHandlers = {
	// SAFETY: only the typed Flux wrappers and recovery wrappers invoke these commands.
	get_flux_operation_state: (args: FluxOperationArgs) => fluxOperationStateMock((args.request as FluxOperationRequest).target),
	// SAFETY: the typed Flux preview wrapper sends a complete request.
	preview_flux_operation: (args: FluxOperationArgs) => fluxOperationPreviewMock(args.request as FluxOperationRequest),
	execute_flux_operation: (args: FluxOperationArgs) => executeFluxOperationMock(args.confirmation?.reviewId),
};

type RecoveryHandlers = Record<"get_recovery_snapshot" | "get_recovery_report", (args: MockArgs) => object>;

/** Recovery reads of Flux objects. `argo` answers for an Application. */
export function fluxRecoveryHandlers(argo?: RecoveryHandlers) {
	const other = (handler: keyof RecoveryHandlers, args: MockArgs) => {
		if (!argo) throw validation("Browser mocks read recovery evidence of Flux objects only.");
		return argo[handler](args);
	};
	return {
		get_recovery_snapshot: (args: MockArgs) => {
			// SAFETY: only the typed recovery wrapper invokes this command.
			const target = args.target as RecoveryTarget;
			return target.kind === "Application" ? other("get_recovery_snapshot", args) : fluxRecoverySnapshotMock(args.clusterContext ?? "mock-dev", target);
		},
		get_recovery_report: (args: MockArgs) => {
			// SAFETY: only the typed recovery wrapper invokes this command.
			// oxlint-disable-next-line anti-slop/no-chained-type-assertions -- MockArgs types the other commands' requests, whose action names differ.
			const request = args.request as object as RecoveryRequest;
			return request.target.kind === "Application" ? other("get_recovery_report", args) : fluxRecoveryReportMock(args.clusterContext ?? "mock-dev", request);
		},
	};
}
