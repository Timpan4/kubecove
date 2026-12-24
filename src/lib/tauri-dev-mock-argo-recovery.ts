import type { DeliveryEvidence, DeliveryObjectRef, DeliveryWorkload } from "./delivery-types";
import type { ArgoApplicationInspector, ArgoOperationRequest, ArgoRecordedSync, ArgoResourceAction, ArgoResourceComparison } from "./gitops-types";
import type { RecoveryReport, RecoveryRequest, RecoverySnapshot, RecoveryStage, RecoveryStageKind, RecoveryStageState, RecoveryTarget, RecoveryVerdict } from "./recovery-types";
import type { MockArgs } from "./tauri-dev-mock-contract";
import { now } from "./tauri-dev-mock-data";

// Recorded syncs, running operations, server-reported actions and recovery reports for Application
// tenant-ledger (`e2e/parity/scenarios/argo-recovery.json`). Refusals read as
// `commands/argo/operations` writes them, reports as `commands/recovery` does.

export const ARGO_RECOVERY_STATES = [
	"base",
	/** A failed sync is recorded and its workload is not ready. */
	"blocked",
	"running",
	/** Another operation runs now, as after someone else started one. */
	"replaced",
	/** Argo CD no longer reports any resource action. */
	"withdrawn",
	"review-fails",
	/** The next submission is sent, nothing is stored and its answer is lost. */
	"lost-answer",
	/** As above, but Argo CD stored the operation. */
	"lost-answer-stored",
	/** The submitted operation ends, and its workload recovers or does not. */
	"recovered",
	"still-failing",
	/** The Application syncs several sources and sets a sync option of its own. */
	"several-sources",
	/** As "blocked", and the Application manages a second workload. */
	"several-workloads",
] as const;
export type ArgoRecoveryState = (typeof ARGO_RECOVERY_STATES)[number];

export const ARGO_RECOVERY_REVISION = "9b7e4d2c81f05a3e6d9c2b1a0f8e7d6c5b4a3921";
const RETRIED_AT = "2026-06-29T10:00:05Z";

export const argoRecordedSyncFixture: ArgoRecordedSync = {
	startedAt: "2026-06-29T09:12:00Z",
	phase: "Failed",
	message: "one or more synchronization tasks completed unsuccessfully",
	initiatedBy: "automated sync",
	revision: ARGO_RECOVERY_REVISION,
	revisions: [],
	prune: true,
	dryRun: false,
	force: false,
	skipsHooks: true,
	syncOptions: ["CreateNamespace=true"],
	resources: [],
};

export const argoResourceActionsFixture: ArgoResourceAction[] = [
	{ name: "restart", displayName: "Restart", disabled: true },
	{ name: "scale", displayName: "Scale", params: [{ name: "replicas", type: "integer", default: "1" }] },
];

interface OperationFixture {
	phase: "Running" | "Succeeded" | "Failed";
	startedAt: string;
	message: string;
	initiatedBy: string;
}

const failedSync: OperationFixture = { phase: "Failed", startedAt: argoRecordedSyncFixture.startedAt, message: argoRecordedSyncFixture.message ?? "", initiatedBy: "automated sync" };
const runningSync: OperationFixture = { phase: "Running", startedAt: "2026-06-29T09:58:00Z", message: "waiting for healthy state of apps/StatefulSet/ledger", initiatedBy: "alex" };
const replacementSync: OperationFixture = { ...runningSync, startedAt: "2026-06-29T09:59:30Z", initiatedBy: "sam" };

let state: ArgoRecoveryState = "base";
let operation = failedSync;
let actions = argoResourceActionsFixture;
let reviewed: ArgoOperationRequest | null = null;
let loseAnswer = false;
let severalWorkloads = false;
let submissions = 0;

export function configureArgoRecovery(next: ArgoRecoveryState): void {
	state = next;
	switch (next) {
		case "base":
		case "blocked":
		case "several-workloads":
		case "running":
			operation = next === "running" ? runningSync : failedSync;
			actions = argoResourceActionsFixture;
			loseAnswer = false;
			severalWorkloads = next === "several-workloads";
			submissions = 0;
			break;
		case "replaced": operation = replacementSync; break;
		case "withdrawn": actions = []; break;
		case "lost-answer":
		case "lost-answer-stored": loseAnswer = true; break;
		case "recovered":
		case "still-failing":
			if (operation.phase === "Running") operation = { ...operation, phase: "Succeeded", message: "successfully synced (all tasks run)" };
			break;
	}
}

/** Submissions Argo CD received since the last setup, for scenarios that must send none or one. */
export const argoRecoverySubmissions = () => submissions;

const refuse = (message: string) => ({ kind: "argoOperationUnavailable", message });
/** Sync options of the Application itself, which the review adds the chosen ones to. */
const APPLICATION_OPTIONS = ["ServerSideApply=true"];
const applies = (args: MockArgs) => state !== "base" && args.application?.name === "tenant-ledger";

function operationState() {
	return {
		phase: operation.phase,
		startedAt: operation.startedAt,
		message: operation.message,
		operation: {
			initiatedBy: operation.initiatedBy === "automated sync" ? { automated: true } : { username: operation.initiatedBy },
			sync: { revision: ARGO_RECOVERY_REVISION, prune: true, syncOptions: argoRecordedSyncFixture.syncOptions },
		},
	};
}

function review(request: ArgoOperationRequest) {
	const bound = { ...request };
	const { transport, action } = request;
	const answer = { allowed: true, transport, action, reason: null, sessionId: "mock-recovery-session", expiresAt: Date.parse(now) + 300_000 };
	if (state === "review-fails") throw { kind: "forbidden", message: "applications.argoproj.io \"tenant-ledger\" is forbidden: permission denied" };
	if (transport === "kubernetes" && !["refresh", "hardRefresh", "sync", "retry"].includes(action)) throw refuse("operation unavailable in Kubernetes fallback");
	if (action === "retry") {
		if (operation.phase === "Running") throw refuse("an Argo CD operation is still in progress; wait for it to finish");
		Object.assign(bound, { revision: ARGO_RECOVERY_REVISION, prune: true, dryRun: null, replace: false, expectedOperationStartedAt: operation.startedAt });
		reviewed = bound;
		return { ...answer, reviewedRequest: bound, syncOptions: argoRecordedSyncFixture.syncOptions, recordedSync: argoRecordedSyncFixture };
	}
	if (action === "terminate") {
		if (operation.phase !== "Running") throw refuse("no Argo CD operation is running");
		bound.expectedOperationStartedAt = operation.startedAt;
		reviewed = bound;
		return { ...answer, reviewedRequest: bound, activeOperation: { startedAt: operation.startedAt, phase: operation.phase, revision: ARGO_RECOVERY_REVISION, initiatedBy: operation.initiatedBy } };
	}
	if (action === "resourceAction") requireReportedAction(bound);
	if (action === "sync") {
		if (request.revision && state === "several-sources") throw refuse("Argo CD ignores a single revision for an Application with several sources");
		reviewed = bound;
		const replaces = request.replace || state === "several-sources";
		return { ...answer, reviewedRequest: bound, syncOptions: replaces ? [...APPLICATION_OPTIONS, "Replace=true"] : APPLICATION_OPTIONS };
	}
	reviewed = bound;
	return { ...answer, reviewedRequest: bound };
}

function requireReportedAction(request: ArgoOperationRequest): void {
	const action = actions.find((candidate) => candidate.name === request.resourceAction);
	if (!action) throw refuse("resource action is not reported by Argo CD");
	if (action.disabled) throw refuse("resource action is disabled by Argo CD");
}

function store({ action }: ArgoOperationRequest): void {
	if (action === "terminate") operation = { ...operation, phase: "Failed", message: "Operation terminated" };
	if (action === "retry" || action === "sync") operation = { ...runningSync, startedAt: RETRIED_AT, initiatedBy: "mock-user", message: "one or more tasks are running" };
}

function submit() {
	const request = reviewed;
	reviewed = null;
	if (!request) throw refuse("operation session is unknown or expired");
	if (request.action === "terminate" && request.expectedOperationStartedAt !== operation.startedAt) throw refuse("another Argo CD operation replaced the one you reviewed");
	if (request.action === "resourceAction") requireReportedAction(request);
	submissions += 1;
	if (state !== "lost-answer") store(request);
	if (loseAnswer) throw { kind: "transport", message: "The operation was sent, but its result is unconfirmed. Argo CD request failed: operation timed out" };
	return { accepted: true, transport: request.transport, message: "Argo CD accepted operation", operation: null };
}

const ledger = (cluster: string): DeliveryObjectRef => ({ cluster, apiVersion: "apps/v1", kind: "StatefulSet", namespace: "tenant-ledger", name: "ledger", uid: "mock-uid-ledger" });
const controllerRef = (cluster: string, { apiVersion, kind, namespace, name, uid }: RecoveryTarget): DeliveryObjectRef => ({ cluster, apiVersion, kind, namespace, name, uid });

function ledgerWorkload(cluster: string, ready: boolean): DeliveryWorkload {
	const image = "example/ledger:3.1.0";
	return {
		object: ledger(cluster),
		templateImages: [image],
		pods: [{
			object: { cluster, apiVersion: "v1", kind: "Pod", namespace: "tenant-ledger", name: "ledger-0", uid: "mock-uid-ledger-0" },
			ready,
			revision: "current",
			containers: [{ name: "app", image, reportedImage: image, ready, ...(!ready && { reason: "CrashLoopBackOff" }) }],
		}],
		podsTruncated: false,
		rollout: ready ? "complete" : "failed",
	};
}

function recoverySnapshot(cluster: string, target: RecoveryTarget, startedAt?: string, phase?: string): RecoverySnapshot {
	const argo = target.kind === "Application";
	return {
		readAt: now,
		provider: argo ? "argo" : "flux",
		controller: controllerRef(cluster, target),
		resourceVersion: "42",
		operation: { ...(startedAt && { id: startedAt }), ...(phase && { phase }) },
		appliedRevisions: ["3f2a9c1be07d45f6a8c1d2e3f4a5b6c7d8e9f0a1"],
		workloads: [{ object: ledger(cluster), generation: 4, templateImages: ["example/ledger:3.0.2"], podUids: ["mock-uid-ledger-old"] }],
		gaps: [],
	};
}

type StageText = [state: RecoveryStageState, message: string];
const STAGE_KINDS = ["accepted", "acknowledged", "finished", "revision", "workload"] as const satisfies readonly RecoveryStageKind[];
const NOT_APPLICABLE: StageText = ["notApplicable", "This operation has no such stage."];

function report(controller: DeliveryObjectRef, verdict: RecoveryVerdict, summary: string, texts: StageText[], workloads: DeliveryWorkload[], startedAt?: string): RecoveryReport {
	const evidence = (kind: RecoveryStageKind): DeliveryEvidence[] => {
		if (kind === "workload") return workloads.map(({ object }) => ({ basis: "liveObservation", object, field: "status" }));
		if (kind === "accepted") return [{ basis: "controllerReport", object: controller, field: "status.operationState", ...(startedAt && { recordedAt: startedAt }) }];
		if (kind === "acknowledged" && startedAt) return [{ basis: "controllerReport", object: controller, field: "status.operationState.startedAt", recordedAt: startedAt }];
		return [];
	};
	const stages = STAGE_KINDS.map((kind, index): RecoveryStage => {
		const [stageState, message] = texts[index] ?? NOT_APPLICABLE;
		return { kind, state: stageState, message, evidence: stageState === "confirmed" || stageState === "failed" || (kind === "accepted" && stageState === "unknown") ? evidence(kind) : [] };
	});
	return { readAt: now, controller, verdict, summary, stages, workloads, gaps: [] };
}

const READY = "StatefulSet tenant-ledger/ledger rolled out, and its 1 Pod is ready.";
const ALL_READY = "All 2 workloads of Application argocd/tenant-ledger are rolled out, and their Pods are ready.";
const UNCHANGED = "StatefulSet tenant-ledger/ledger has not changed since the action was sent.";
const SCALED = "StatefulSet tenant-ledger/ledger has 1 ready Pod, but nothing shows that the action replaced its Pods.";
const SAME_SETTINGS = "An operation with the same settings ran. KubeCove cannot tell whether it is this request.";
const NOT_ESTABLISHED: StageText = ["unknown", "The stage before it does not establish this."];
const FAILING = "StatefulSet tenant-ledger/ledger did not recover: container app in Pod ledger-0 reports CrashLoopBackOff.";

function recoveryReport(cluster: string, request: RecoveryRequest, live: { phase?: string | null; startedAt?: string | null }): RecoveryReport {
	const controller = controllerRef(cluster, request.target);
	if (request.action === "argoResourceAction") {
		if (loseAnswer && state !== "recovered") return report(controller, "inProgress", UNCHANGED, [NOT_APPLICABLE, NOT_APPLICABLE, NOT_APPLICABLE, NOT_APPLICABLE, ["waiting", UNCHANGED]], [ledgerWorkload(cluster, false)]);
		// A scale keeps the Pods, and an autoscaler makes the same change.
		return report(controller, "unknown", SCALED, [NOT_APPLICABLE, NOT_APPLICABLE, NOT_APPLICABLE, NOT_APPLICABLE, ["unknown", SCALED]], [ledgerWorkload(cluster, true)]);
	}
	const startedAt = live.startedAt ?? undefined;
	const started: StageText = ["confirmed", `Argo CD started the operation at ${startedAt}.`];
	const stored: StageText = ["confirmed", "Argo CD stored the operation."];
	if (request.action === "argoTerminate" && live.phase === "Running") {
		const unseen = "The operation still runs, and Argo CD does not report a termination.";
		return report(controller, "unknown", unseen, [["unknown", unseen], NOT_ESTABLISHED, NOT_ESTABLISHED], [], startedAt);
	}
	if (request.action === "argoTerminate") {
		const ended: StageText = ["confirmed", "The operation ended as Failed, and resources it already applied may remain."];
		return report(controller, "completed", ended[1], [ended, ended, ended], [], startedAt);
	}
	if (!startedAt || startedAt === request.snapshot.operation.id) {
		const unseen = "The Application shows neither a pending nor a new operation.";
		return report(controller, "unknown", unseen, [["unknown", unseen], NOT_ESTABLISHED, NOT_ESTABLISHED, NOT_ESTABLISHED, NOT_ESTABLISHED], []);
	}
	if (request.submissionUnconfirmed) {
		const accepted: StageText = ["unknown", SAME_SETTINGS];
		const rest: StageText[] = live.phase === "Running"
			? [["waiting", "That operation has not ended."], ["waiting", "This waits for the stage before it."], ["waiting", "StatefulSet tenant-ledger/ledger is judged once the operation finishes."]]
			: [["unknown", `That operation ended as ${live.phase}.`], NOT_ESTABLISHED, ["unknown", "StatefulSet tenant-ledger/ledger has 1 ready Pod, but this operation does not show that it delivered it."]];
		return report(controller, "unknown", SAME_SETTINGS, [accepted, NOT_ESTABLISHED, ...rest], [ledgerWorkload(cluster, live.phase !== "Running")], startedAt);
	}
	if (live.phase === "Running") {
		const running = "The operation is still running.";
		return report(controller, "inProgress", running, [stored, started, ["waiting", running], ["waiting", "The revision is not applied yet."], ["waiting", "StatefulSet tenant-ledger/ledger has not changed yet."]], [ledgerWorkload(cluster, false)], startedAt);
	}
	const applied: StageText = ["confirmed", `Application ${request.target.namespace}/${request.target.name} reports ${ARGO_RECOVERY_REVISION.slice(0, 12)} applied.`];
	const ready = state !== "still-failing";
	const recovered = severalWorkloads && !request.workload ? ALL_READY : READY;
	const summary = ready ? recovered : FAILING;
	return report(controller, ready ? "recovered" : "notRecovered", summary, [stored, started, ["confirmed", "The operation succeeded."], applied, [ready ? "confirmed" : "failed", summary]], [ledgerWorkload(cluster, ready)], startedAt);
}

/** The Application document, when the scripted state needs another one than the shared fixture. */
export function argoRecoveryApplicationYaml(name: string): string | undefined {
	return state === "several-sources" && name === "tenant-ledger" ? SEVERAL_SOURCES_YAML : undefined;
}

const SEVERAL_SOURCES_YAML = `apiVersion: argoproj.io/v1alpha1
kind: Application
metadata:
  name: tenant-ledger
  namespace: argocd
spec:
  project: default
  sources:
    - repoURL: https://git.example.test/ledger/deploy.git
      path: overlays/production
      targetRevision: main
    - repoURL: https://charts.example.test
      chart: ledger
      targetRevision: 3.1.0
  destination:
    server: https://kubernetes.default.svc
    namespace: tenant-ledger
  syncPolicy:
    syncOptions:
      - ServerSideApply=true
`;

type ArgoHandlers = {
	get_argo_application_inspector: (args: MockArgs) => object;
	get_argo_resource_comparison: (args: MockArgs) => object;
	preflight_argo_operation: (args: MockArgs) => object;
	run_argo_operation: () => object;
};

/** Answers for tenant-ledger once a scenario sets it up. Every other read keeps the shared fixture. */
export function argoRecoveryHandlers(base: ArgoHandlers) {
	// SAFETY: the shared handlers answer with the typed fixtures of the commands they are named after.
	const inspect = (args: MockArgs) => base.get_argo_application_inspector(args) as ArgoApplicationInspector;
	const inspected = (args: MockArgs): ArgoApplicationInspector => applies(args) ? { ...inspect(args), operationState: operationState() } : inspect(args);
	const live = (target: RecoveryTarget) => {
		if (target.kind !== "Application") return {};
		// SAFETY: every fixture operation state is null or has these two text fields.
		return (inspected({ application: { name: target.name, namespace: target.namespace } }).operationState ?? {}) as { phase?: string; startedAt?: string };
	};
	return {
		get_argo_application_inspector: inspected,
		get_argo_resource_comparison: (args: MockArgs) => {
			// SAFETY: the shared handler answers with a typed comparison.
			const comparison = base.get_argo_resource_comparison(args) as ArgoResourceComparison;
			return applies(args) && args.transport === "connected" && args.resource?.kind === "StatefulSet" ? { ...comparison, availableActions: actions } : comparison;
		},
		preflight_argo_operation: (args: MockArgs) => {
			if (!args.request || !applies({ application: args.request.application })) return base.preflight_argo_operation(args);
			// SAFETY: the typed wrapper sends a complete operation request.
			return review(args.request as ArgoOperationRequest);
		},
		run_argo_operation: () => state === "base" ? base.run_argo_operation() : submit(),
		get_recovery_snapshot: (args: MockArgs) => {
			// SAFETY: only the typed recovery wrapper invokes this command.
			const target = args.target as RecoveryTarget;
			const { startedAt, phase } = live(target);
			return recoverySnapshot(args.clusterContext ?? "mock-dev", target, startedAt, phase);
		},
		get_recovery_report: (args: MockArgs) => {
			// SAFETY: only the typed recovery wrapper invokes this command.
			// oxlint-disable-next-line anti-slop/no-chained-type-assertions -- MockArgs types the other commands' requests, whose action names differ.
			const request = args.request as object as RecoveryRequest;
			return recoveryReport(args.clusterContext ?? "mock-dev", request, live(request.target));
		},
	};
}
