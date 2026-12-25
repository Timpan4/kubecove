import { parseAllDocuments, stringify } from "yaml";
import type { ResourceActionKind } from "./operations-types";
import type {
	NodeDrainOptions, PlanFailurePolicy, PlanIntent, PlanItem, PlanItemOutcome, PlanItemOutcomeState, PlanObjectRef, PlanPreview, PlanRequest, PlanRun, PlanRunState,
} from "./plans-types";
import type { MockHandler } from "./tauri-dev-mock-contract";
import { mockProjectObjects } from "./tauri-dev-mock-manifest-project-data";
import { isRecord } from "./type-guards";

// Multi-object reviewed Plans (ADR 0045) and Node drain (ADR 0046), scripted by
// `e2e/parity/scenarios/plans.json`. A run is a list of frames. Each read shows the next one, so
// nothing depends on time.

export const PLAN_STATES = [
	"ready",
	/** The second object is denied in the review. */
	"denied-item",
	/** Nothing can be confirmed. */
	"blocked",
	/** The review itself is refused. */
	"review-refused",
	/** The start is refused after the review. */
	"start-refused",
	/** The run starts and its answer is lost. */
	"lost-start-answer",
	/** The second object changes after the review. */
	"changed-after-review",
	/** The answer for the second object is lost. */
	"unconfirmed",
	/** A PodDisruptionBudget refuses the second Pod of a drain until a scenario allows it. */
	"budget-refuses",
	/** Changes the run that waits, and keeps everything else. */
	"budget-allows",
	/** The backend session ended, so its runs are gone. */
	"runs-gone",
] as const;
export type PlanMockState = (typeof PLAN_STATES)[number];

const STARTED = "2026-06-29T10:00:00Z";
const FINISHED = "2026-06-29T10:00:30Z";
const BUDGET_REFUSED = "PodDisruptionBudget payments/protect-api refused the eviction. KubeCove tries again until the wait per Pod ends.";

interface MockRun {
	/** The frame that the last answer showed is first. */
	frames: PlanRun[];
	preview: PlanPreview;
	held: boolean;
}

let state: PlanMockState = "ready";
let pending: PlanPreview | null = null;
let runs: MockRun[] = [];
let starts = 0;
let sequence = 0;

export function configurePlans(next: PlanMockState): void {
	if (next === "budget-allows") {
		for (const run of runs) {
			if (!run.held) continue;
			run.held = false;
			run.frames = [...run.frames, ...allowedFrames(run.preview, last(run))];
		}
		return;
	}
	runs = [];
	if (next === "runs-gone") return;
	state = next;
	pending = null;
	starts = 0;
}

/** Start commands that the backend accepted since the last setup. */
export const planStarts = () => starts;

function last({ frames }: MockRun): PlanRun {
	const frame = frames.at(-1);
	if (!frame) throw new Error("A mock run needs a frame.");
	return frame;
}

const title = ({ kind, namespace, name }: PlanObjectRef) => `${kind} ${namespace ? `${namespace}/` : ""}${name}`;

/** Not SHA-256, only stable for the same input. */
function mockDigest(input: string): string {
	let digest = "";
	for (let round = 0; digest.length < 64; round += 1) {
		let hash = 0x811c9dc5 ^ round;
		for (let index = 0; index < input.length; index += 1) hash = Math.imul(hash ^ input.charCodeAt(index), 0x01000193) >>> 0;
		digest += hash.toString(16).padStart(8, "0");
	}
	return digest;
}

type ItemDraft = Omit<PlanItem, "id" | "review" | "notices"> & Partial<Pick<PlanItem, "review" | "notices">>;

const EFFECTS = {
	edit: (who) => `Change ${who}.`,
	restart: (who) => `Replace the Pods of ${who} gradually.`,
	pause: (who) => `Pause rollouts of ${who}.`,
	resume: (who) => `Resume rollouts of ${who}.`,
	rollback: (who) => `Roll ${who} back.`,
	delete: (who) => `Delete ${who} and what Kubernetes deletes with it.`,
} satisfies Record<ResourceActionKind, (who: string) => string>;

function bulkItems({ action, targets }: Extract<PlanIntent, { source: "bulkAction" }>): ItemDraft[] {
	return targets.map(({ uid, ...target }) => {
		const metadata = { name: target.name, ...(target.namespace && { namespace: target.namespace }), uid };
		const document = { apiVersion: target.apiVersion, kind: target.kind, metadata };
		const before = stringify(target.apiVersion === "apps/v1" ? { ...document, spec: { paused: false } } : document);
		const after = action === "restart"
			? stringify({ ...document, spec: { paused: false, template: { metadata: { annotations: { "kubectl.kubernetes.io/restartedAt": STARTED } } } } })
			: stringify({ ...document, spec: { paused: action === "pause" } });
		const replicaSet = target.kind === "Pod" ? /^(.+-[a-z0-9]{9,10})-[a-z0-9]{5}$/.exec(target.name)?.[1] : undefined;
		return {
			operation: action, target, effect: EFFECTS[action](title(target)), uid, resourceVersion: "41", beforeYaml: before,
			...(action !== "delete" && { afterYaml: after }),
			...(replicaSet && { managedBy: { apiVersion: "apps/v1", kind: "ReplicaSet", ...(target.namespace && { namespace: target.namespace }), name: replicaSet } }),
			...(target.name === "checkout-worker" && { managedBy: { apiVersion: "argoproj.io/v1alpha1", kind: "Application", namespace: "argocd", name: "shop" } }),
		};
	});
}

function drainItems(node: string, uid: string, options: NodeDrainOptions = {}): ItemDraft[] {
	const nodeYaml = (spec: { unschedulable?: boolean }) => stringify({ apiVersion: "v1", kind: "Node", metadata: { name: node }, spec });
	const pod = (namespace: string, name: string, owner: string, ownerName: string): ItemDraft => ({
		operation: "evict", target: { apiVersion: "v1", kind: "Pod", namespace, name }, effect: `Evict Pod ${namespace}/${name}.`, uid: `mock-uid-drain-${name}`,
		managedBy: { apiVersion: "apps/v1", kind: owner, namespace, name: ownerName },
	});
	return [
		{ operation: "cordon", target: { apiVersion: "v1", kind: "Node", name: node }, effect: "Stop new Pods from being scheduled on this Node.", uid, resourceVersion: "41", beforeYaml: nodeYaml({}), afterYaml: nodeYaml({ unschedulable: true }) },
		{ ...pod("payments", "checkout-worker-6bfbd7d5dd-9qj2f", "ReplicaSet", "checkout-worker-6bfbd7d5dd"), notices: ["No PodDisruptionBudget selects this Pod."] },
		{ ...pod("payments", "payments-api-7d9c9b7f8d-k2r9p", "ReplicaSet", "payments-api-7d9c9b7f8d"), notices: ["PodDisruptionBudget payments/protect-api allows 0 disruptions now, so this eviction can wait."] },
		{
			...pod("monitoring", "grafana-5d7864bb9c-4twqz", "ReplicaSet", "grafana-5d7864bb9c"),
			...(options.deleteEmptyDirData
				? { notices: ["The data in emptyDir volume storage is lost."] }
				: { review: "blocked" as const, reason: "This Pod has local data in emptyDir volume storage. Allow its loss to evict it." }),
		},
		{
			...pod("kube-system", "kindnet-x7k2p", "DaemonSet", "kindnet"),
			...(options.ignoreDaemonSets
				? { review: "excluded" as const, reason: "A DaemonSet controls this Pod, so it stays on the Node." }
				: { review: "blocked" as const, reason: "A DaemonSet controls this Pod. Leave DaemonSet Pods in place to drain this Node." }),
		},
	];
}

const SECRET_LEFT_OUT = "KubeCove does not apply Secrets. Create it in another way.";
/** The kinds that a manifest Plan can create (ADR 0045). The mock cluster has none of the objects yet. */
const CREATED = new Set([
	"v1 Pod", "apps/v1 Deployment", "apps/v1 StatefulSet", "apps/v1 DaemonSet", "batch/v1 Job", "batch/v1 CronJob",
	"v1 Service", "networking.k8s.io/v1 Ingress", "v1 ConfigMap", "v1 PersistentVolumeClaim", "v1 Namespace",
]);

function manifestItem(target: PlanObjectRef, afterYaml: string, origin: PlanItem["origin"]): ItemDraft {
	// Neither is looked up in the cluster, so nobody knows whether it would be created.
	const left = { operation: "apply" as const, target, effect: `Apply ${title(target)}.`, origin };
	if (target.apiVersion === "v1" && target.kind === "Secret") return { ...left, review: "excluded", reason: SECRET_LEFT_OUT };
	if (!CREATED.has(`${target.apiVersion} ${target.kind}`)) return { ...left, review: "blocked", reason: `A Plan does not create or change ${target.kind} objects.` };
	return { operation: "create", target, effect: `Create ${title(target)}.`, afterYaml, origin };
}

function manifestItems({ files, kustomizeEntry, defaultNamespace }: Extract<PlanIntent, { source: "manifests" }>): ItemDraft[] {
	// A project is scripted by entry, as its preview is. Without an entry the plain manifests are planned.
	const isProject = files.some(({ path }) => path.endsWith("kustomization.yaml"));
	if (kustomizeEntry !== undefined || isProject) {
		const objects = mockProjectObjects.get(kustomizeEntry ?? "");
		if (!objects) throw { kind: "validation", message: "This project has no such entry." };
		return objects.map(({ object, origin, yaml }) =>
			manifestItem({ ...object, ...(!object.namespace && defaultNamespace && { namespace: defaultNamespace }) }, yaml, origin));
	}
	return files.flatMap(({ path, content }) => parseAllDocuments(content).flatMap((document): ItemDraft[] => {
		const value: unknown = document.toJS();
		if (!isRecord(value) || !isRecord(value.metadata)) return [];
		const namespace = value.metadata.namespace ?? defaultNamespace;
		const target: PlanObjectRef = { apiVersion: String(value.apiVersion), kind: String(value.kind), name: String(value.metadata.name), ...(namespace && { namespace: String(namespace) }) };
		return [manifestItem(target, stringify(value), { path, line: content.slice(0, document.range[0]).split("\n").length })];
	}));
}

export function planPreviewMock({ clusterContext, intent, onFailure = "stop" }: PlanRequest): PlanPreview {
	pending = null;
	if (state === "review-refused") throw { kind: "forbidden", message: "Nothing was written. Kubernetes denied the permission check of this Plan." };
	const drafts = intent.source === "bulkAction" ? bulkItems(intent)
		: intent.source === "nodeDrain" ? drainItems(intent.node, intent.uid, intent.options)
			: manifestItems(intent);
	const items = drafts.map((draft, index): PlanItem => {
		const item: PlanItem = { review: "ready", notices: [], ...draft, id: `item-${index + 1}` };
		if (state === "blocked") return { ...item, review: "unavailable", reason: "The dry run got no answer, so this change was not checked." };
		if (state === "denied-item" && index === 1) return { ...item, review: "denied", reason: `Kubernetes denied ${item.operation} of ${title(item.target)}.` };
		return item;
	});
	const ready = items.filter(({ review }) => review === "ready").length;
	const stuck = items.some(({ review }) => review === "denied" || review === "blocked" || review === "unavailable");
	const confirmable = ready > 0 && (!stuck || intent.source === "bulkAction");
	const preview: PlanPreview = {
		...(confirmable ? { reviewId: `mock-plan-review-${++sequence}` } : {
			blockedReason: ready ? "Some objects cannot be changed, so nothing in this Plan can start." : "No object is ready, so there is nothing to start.",
		}),
		kind: intent.source,
		clusterContext,
		inputDigest: mockDigest(JSON.stringify([intent, onFailure])),
		onFailure,
		items,
		notices: intent.source === "nodeDrain" ? ["Pods that other controllers create during the drain are not in this review."] : [],
	};
	if (confirmable) pending = preview;
	return preview;
}

/** A preview of another command becomes the one pending review, as the shared Rust store keeps it. */
export function registerPlanPreviewMock(preview: PlanPreview): PlanPreview {
	pending = preview.reviewId ? preview : null;
	return preview;
}

const firstState = (review: PlanItem["review"]): PlanItemOutcomeState => (review === "ready" ? "pending" : review === "unchanged" ? "unchanged" : "excluded");

function frame(run: PlanRun, changes: ReadonlyMap<string, Partial<PlanItemOutcome>>, runState: PlanRunState = "running"): PlanRun {
	const items = run.items.map((item) => ({ ...item, ...changes.get(item.id) }));
	return { ...run, state: runState, items, ...(runState !== "running" && runState !== "stopping" && { finishedAt: FINISHED }) };
}

/** Runs the open items of `from` one by one, up to the first that ends otherwise. */
function advance(from: PlanRun, onFailure: PlanFailurePolicy, ending: (index: number, item: PlanItemOutcome) => Partial<PlanItemOutcome> | "hold" | null): PlanRun[] {
	const frames: PlanRun[] = [];
	let current = from;
	const open = from.items.filter((item) => item.state === "pending" || item.state === "running");
	let failed = from.items.some((item) => item.state === "failed");
	for (const [index, item] of open.entries()) {
		current = frame(current, new Map([[item.id, { state: "running" }]]));
		const result = ending(index, item);
		if (result === "hold") {
			frames.push(current, frame(current, new Map([[item.id, { state: "running", message: BUDGET_REFUSED }]])));
			return frames;
		}
		frames.push(current);
		const outcome = result ?? { state: "applied", message: undefined };
		failed ||= outcome.state !== "applied";
		const stops = outcome.state === "unconfirmed" || (outcome.state === "failed" && onFailure === "stop");
		const rest = stops ? open.slice(index + 1) : [];
		const changes = new Map<string, Partial<PlanItemOutcome>>([[item.id, outcome], ...rest.map(({ id }) => [id, { state: "notStarted" }] as const)]);
		if (stops || index === open.length - 1) {
			frames.push(frame(current, changes, failed ? "partial" : "completed"));
			return frames;
		}
		current = frame(current, changes);
	}
	return frames;
}

function runFrames(preview: PlanPreview, mode: PlanMockState, runId: string): PlanRun[] {
	const first: PlanRun = {
		runId, kind: preview.kind, clusterContext: preview.clusterContext, inputDigest: preview.inputDigest, state: "running", startedAt: STARTED,
		items: preview.items.map(({ id, operation, target, review, reason }) => ({ id, operation, target, state: firstState(review), ...(reason && { message: reason }) })),
	};
	return advance(first, preview.onFailure, (index, item) => {
		if (mode === "budget-refuses" && preview.kind === "nodeDrain" && index === 2) return "hold";
		if (index !== 1) return null;
		if (mode === "changed-after-review") return { state: "failed", message: `${title(item.target)} changed since the review. Nothing was written for it.` };
		if (mode === "unconfirmed") return { state: "unconfirmed", message: "The answer from Kubernetes was lost, so this change may or may not be stored." };
		return null;
	});
}

const allowedFrames = (preview: PlanPreview, held: PlanRun) => advance(held, preview.onFailure, () => null).slice(1);

/** What a started review answers, for a fixture whose preview comes from another command. */
export const planRunFramesMock = (preview: PlanPreview): PlanRun[] => runFrames(preview, "ready", "mock-plan-run");

/** The object in flight ends first, then nothing else starts. */
function stopFrames(run: PlanRun): PlanRun[] {
	const changes = run.items.flatMap((item): [string, Partial<PlanItemOutcome>][] => {
		if (item.state === "running") return [[item.id, item.message === BUDGET_REFUSED ? { state: "failed", message: "The PodDisruptionBudget still refused the eviction. The Pod was not evicted." } : { state: "applied" }]];
		return item.state === "pending" ? [[item.id, { state: "notStarted" }]] : [];
	});
	return [frame(run, new Map(), "stopping"), frame(run, new Map(changes), "stopped")];
}

export function startPlanMock(reviewId: string | undefined): PlanRun {
	const preview = pending;
	pending = null;
	if (!preview?.reviewId || preview.reviewId !== reviewId) throw { kind: "confirmationRequired", message: "Nothing was started. The Plan review is missing, superseded, or already used." };
	if (state === "start-refused") throw { kind: "forbidden", message: "Nothing was started. The connection of this context changed since the review." };
	starts += 1;
	const run: MockRun = { preview, held: state === "budget-refuses" && preview.kind === "nodeDrain", frames: runFrames(preview, state, `mock-plan-run-${sequence}`) };
	runs.unshift(run);
	if (state === "lost-start-answer") throw new Error("The connection closed before an answer arrived.");
	return shown(run);
}

function shown({ frames: [current] }: MockRun): PlanRun {
	if (!current) throw new Error("A mock run needs a frame.");
	return current;
}

function findRun(runId: string | undefined): MockRun {
	const run = runs.find((candidate) => shown(candidate).runId === runId);
	if (!run) throw { kind: "notFound", message: "This session has no such Plan run." };
	return run;
}

/** Everything a Plan can answer in one state, for the GPUI fixture to replay. */
export function planCaseMock(mode: PlanMockState, request: PlanRequest) {
	configurePlans(mode);
	try {
		const preview = planPreviewMock(request);
		const frames = preview.reviewId ? runFrames(preview, mode, "mock-plan-run") : [];
		const held = frames.at(-1);
		const waits = held?.state === "running" ? held : undefined;
		return { preview, frames, stopFrames: waits ? stopFrames(waits) : [], allowFrames: waits ? allowedFrames(preview, waits) : [] };
	} finally {
		configurePlans("ready");
	}
}

interface PlanArgs {
	request?: object;
	confirmation?: { reviewId?: string };
}

const requestedRun = (args: PlanArgs) => {
	// SAFETY: only the typed Plan run wrappers invoke these commands.
	const { runId } = args.request as { runId?: string };
	return findRun(runId);
};

export const plansHandlers = {
	// SAFETY: only the typed Plan preview wrapper invokes this command.
	preview_plan: (args: PlanArgs) => planPreviewMock(args.request as PlanRequest),
	start_plan: (args: PlanArgs) => startPlanMock(args.confirmation?.reviewId),
	get_plan_run: (args: PlanArgs) => {
		const run = requestedRun(args);
		if (run.frames.length > 1) run.frames.shift();
		return shown(run);
	},
	list_plan_runs: () => runs.map(shown),
	stop_plan_run: (args: PlanArgs) => {
		const run = requestedRun(args);
		const current = shown(run);
		if (current.state === "running") {
			run.held = false;
			run.frames = stopFrames(current);
		}
		return shown(run);
	},
} satisfies Record<string, MockHandler>;
