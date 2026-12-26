import type {
	HelmChartDetails,
	HelmChartFetchRequest,
	HelmChartFile,
	HelmChartSearchRequest,
	HelmChartSource,
	HelmChartSourceApproval,
	HelmChartSourceRequest,
	HelmOperationAvailability,
	HelmOperationKind,
	HelmOperationPreview,
	HelmOperationRequest,
	HelmOperationRun,
	HelmOperationState,
	HelmOperationTarget,
	HelmReleaseCondition,
} from "./helm-operations-types";
import type { PlanItemOutcomeState } from "./plans-types";
import { helmReleasesFor } from "./tauri-dev-mock-gitops-data";
import { changeItems, chart, crd, deleteItems, digest, FLUX_OWNER, hook, RECORDED, REGISTRY, REPOSITORY, revisions, VALUE_CHANGES, VALUES, VERSIONS } from "./tauri-dev-mock-helm-operations-data";

// Reviewed Helm operations and chart sources (`e2e/parity/scenarios/helm-operations.json`).

export const HELM_OPERATION_STATES = [
	"base",
	/** Another client left the release in an unfinished upgrade. */
	"pending",
	/** The same, long after any operation could still work on it. */
	"abandoned",
	"denied",
	/** The renderer is not installed. Only an uninstall works. */
	"engine-missing",
	/** The next review finds values that the chart's schema refuses. */
	"schema-invalid",
	/** The release gets another revision after the review. */
	"changed-after-review",
	/** What the next confirmed run meets. */
	"run-holds",
	"hook-fails",
	"lost-answer",
	/** Lets a run that holds finish. */
	"run-finishes",
] as const;
export type HelmOperationMockState = (typeof HELM_OPERATION_STATES)[number];
type RunScript = "completes" | "run-holds" | "hook-fails" | "lost-answer";

const OPERATIONS: HelmOperationKind[] = ["upgrade", "rollback", "uninstall"];

let condition: "base" | "pending" | "abandoned" | "denied" | "engine-missing" = "base";
let schemaInvalid = false;
let changed = false;
let script: RunScript = "completes";
let sources: HelmChartSource[] = [];
let held: HelmChartDetails[] = [];
let pending: HelmOperationPreview | undefined;
let runs: HelmOperationRun[] = [];
let submissions = 0;
let sequence = 0;

export function configureHelmOperations(next: HelmOperationMockState): void {
	switch (next) {
		case "base":
		case "pending":
		case "abandoned":
		case "denied":
		case "engine-missing":
			condition = next;
			schemaInvalid = false;
			changed = false;
			script = "completes";
			sources = [];
			held = [];
			pending = undefined;
			runs = [];
			submissions = 0;
			break;
		case "schema-invalid": schemaInvalid = true; break;
		case "changed-after-review": changed = true; break;
		case "run-holds":
		case "hook-fails":
		case "lost-answer": script = next; break;
		case "run-finishes": runs = runs.map((run) => run.state === "running" ? finish(run, "completes") : run); break;
	}
}

/** Operations that wrote to Kubernetes since the last setup. */
export const helmOperationSubmissions = () => submissions;

const refuse = (kind: string, message: string) => ({ kind, message });
const unfinished = (target: Pick<HelmOperationTarget, "name" | "namespace">) =>
	target.name === "grafana" && target.namespace === "monitoring" && (condition === "pending" || condition === "abandoned");

export function operationReleasesFor(context: string | undefined) {
	return helmReleasesFor(context).map((release) => unfinished(release) ? { ...release, status: "pending-upgrade" } : release);
}
const label = (target: HelmOperationTarget) => `${target.namespace}/${target.name}`;
const installed = (target: HelmOperationTarget) =>
	helmReleasesFor(target.clusterContext).find((release) => release.name === target.name && release.namespace === target.namespace);

function blockedReason(operation: HelmOperationKind, target: HelmOperationTarget, current: number | undefined): string | undefined {
	if (unfinished(target) && operation === "upgrade") return `Revision ${current} is an unfinished upgrade. Wait for it, or check who started it.`;
	if (condition === "denied") return `Kubernetes denied create secrets in ${target.namespace}, and a release record needs it.`;
	if (condition === "engine-missing" && operation !== "uninstall") return "The Helm engine is not installed, so KubeCove can only uninstall.";
	if (operation === "rollback" && (current ?? 0) < 2) return "This release has no earlier revision.";
	if (unfinished(target) && condition === "pending" && operation === "rollback") return `Revision ${current} is an unfinished upgrade. A rollback is possible after 2026-06-29 11:10 UTC if it does not finish.`;
	return undefined;
}

function availability(operation: HelmOperationKind, target: HelmOperationTarget, current?: number): HelmOperationAvailability {
	const reason = blockedReason(operation, target, current);
	return { operation, available: !reason, ...(reason && { blockedReason: reason }) };
}

export function helmOperationStateMock(target: HelmOperationTarget): HelmOperationState {
	const release = installed(target);
	const engine = condition === "engine-missing"
		? { available: false, reason: "The Helm engine is not installed, so KubeCove can only uninstall." }
		: { available: true, helmVersion: "v4.3.3" };
	if (!release) {
		return { target, storageKind: "Secret", status: "notInstalled", revisions: [], values: [], owners: [], operations: [availability("install", target)], engine };
	}
	const current = release.revision ?? 1;
	const [latest, ...earlier] = revisions(release.chart ?? release.name, current, release.appVersion);
	const status: HelmReleaseCondition = unfinished(target) ? "pendingUpgrade" : "deployed";
	return {
		target,
		storageKind: "Secret",
		status,
		...(unfinished(target) && { statusMessage: `Revision ${current} is an unfinished upgrade. Another client can still be working on it.` }),
		currentRevision: current,
		revisions: [{ ...latest, status }, ...earlier],
		values: VALUES,
		owners: release.name === "metrics-gateway" ? [FLUX_OWNER] : [],
		operations: OPERATIONS.map((operation) => availability(operation, target, current)),
		engine,
	};
}

const HOOK_EVENTS = { install: "preInstall", upgrade: "preUpgrade", rollback: "preRollback", uninstall: "preDelete" } as const;

function effect(operation: HelmOperationKind, target: HelmOperationTarget, next: number, to?: number): string {
	switch (operation) {
		case "install": return `Install release ${label(target)} as revision ${next}.`;
		case "upgrade": return `Upgrade release ${label(target)} to revision ${next}.`;
		case "rollback": return `Apply the stored manifest of revision ${to} to release ${label(target)} and record it as revision ${next}.`;
		case "uninstall": return `Delete the objects of release ${label(target)} and its history.`;
	}
}

export function helmOperationPreviewMock({ target, intent, skipHooks }: HelmOperationRequest): HelmOperationPreview {
	const { operation } = intent;
	const state = helmOperationStateMock(target);
	const row = state.operations.find((candidate) => candidate.operation === operation);
	if (!row) throw refuse("validation", `Release ${label(target)} already exists.`);
	if (row.blockedReason) throw refuse(condition === "denied" ? "forbidden" : "validation", row.blockedReason);
	const current = state.currentRevision;
	if ("expectedRevision" in intent && intent.expectedRevision !== current) throw refuse("validation", `Release ${label(target)} is at revision ${current} now. Review it again.`);
	const details = "chartDigest" in intent ? held.find((candidate) => candidate.digest === intent.chartDigest) : undefined;
	if ("chartDigest" in intent && !details) throw refuse("validation", "This session no longer holds the chart. Fetch it again.");
	const renders = details !== undefined;
	const missing = details?.dependencies.filter((dependency) => dependency.missing) ?? [];
	const invalid = renders && schemaInvalid;
	const next = (current ?? 0) + 1;
	const toRevision = intent.operation === "rollback" ? intent.toRevision : undefined;
	const install = operation === "install";
	const blocked = missing.length
		? "The chart does not contain its dependency common 2.x.x. Package the chart with its dependencies."
		: invalid ? "The values do not match the chart's schema." : undefined;
	const preview: HelmOperationPreview = {
		...(blocked ? { blockedReason: blocked } : { reviewId: `mock-helm-review-${++sequence}` }),
		target,
		operation,
		effect: effect(operation, target, next, toRevision),
		...(current !== undefined && { fromRevision: current }),
		...(operation !== "uninstall" && { newRevision: next }),
		...(state.revisions[0]?.chart && { chartBefore: state.revisions[0].chart }),
		...(details && { chartAfter: details.chart, chartDigest: details.digest, valuesDigest: digest("d") }),
		...(toRevision !== undefined && { chartAfter: state.revisions.find((revision) => revision.revision === toRevision)?.chart }),
		owners: state.owners,
		values: operation === "uninstall" ? [] : install
			? [{ path: "replicaCount", change: "added", after: "3", redacted: false }]
			: VALUE_CHANGES,
		schema: !renders ? "notApplicable" : invalid ? "failed" : "passed",
		...(invalid && { schemaMessage: "at '/replicaCount': got string, want integer" }),
		missingDependencies: missing,
		items: blocked ? [] : operation === "uninstall" ? deleteItems(target.name, target.namespace) : changeItems(target.name, target.namespace, install),
		hooks: blocked || skipHooks ? [] : [hook(HOOK_EVENTS[operation], target.name, target.namespace)],
		crds: blocked || !renders ? [] : [crd(install)],
		lookups: blocked || !renders ? [] : [{ apiVersion: "v1", kind: "Secret", namespace: target.namespace, name: `${target.name}-auth`, found: !install }],
		notices: operation !== "rollback" ? [] : [
			...(unfinished(target) && condition === "abandoned" ? [`Revision ${current} is an unfinished upgrade. Another Helm client can still be working on it. Roll back only when you know that none is.`] : []),
			"A rollback does not restore data that a hook or a workload changed.",
		],
	};
	pending = blocked ? undefined : preview;
	return preview;
}

const isDone = (state: PlanItemOutcomeState) => state !== "pending" && state !== "running";

/** The run after everything it does, by what it meets. */
function finish(run: HelmOperationRun, meets: RunScript): HelmOperationRun {
	const ended = { ...run, finishedAt: RECORDED };
	const settled = (state: PlanItemOutcomeState) => run.items.map((item) => isDone(item.state) ? item : { ...item, state });
	const uninstall = run.operation === "uninstall";
	if (meets === "hook-fails") {
		const message = "Job failed: BackoffLimitExceeded. The objects were not changed.";
		return {
			...ended, state: "partial", message: "A hook failed, so the later steps were not started. The release is recorded as failed.",
			record: { ...run.record, status: "failed", state: "applied" },
			items: settled("notStarted"),
			hooks: run.hooks.map((entry) => ({ ...entry, state: "failed", message })),
		};
	}
	if (meets === "lost-answer") {
		const unclear = "The answer from Kubernetes was lost, so the change may or may not be stored. KubeCove does not send it again.";
		let first = true;
		return {
			...ended, state: "partial", message: "One change is unconfirmed, so the later steps were not started. Check the object before you start a new review.",
			record: { ...run.record, status: "failed", state: "applied" },
			items: run.items.map((item) => {
				if (isDone(item.state)) return item;
				const state = first ? "unconfirmed" as const : "notStarted" as const;
				const message = first ? unclear : undefined;
				first = false;
				return { ...item, state, ...(message && { message }) };
			}),
			hooks: run.hooks.map((entry) => ({ ...entry, state: "applied" })),
		};
	}
	return {
		...ended, state: "completed",
		message: uninstall ? "Kubernetes accepted every deletion. Objects with finalizers can still be terminating." : "Kubernetes accepted every change. This does not show that the workloads are healthy.",
		record: uninstall ? { status: "notInstalled", state: "applied", message: "The release history was removed." } : { ...run.record, status: "deployed", state: "applied" },
		items: settled("applied"),
		hooks: run.hooks.map((entry) => ({ ...entry, state: "applied" })),
		crds: run.crds.map((entry) => entry.state === "pending" ? { ...entry, state: "applied" } : entry),
	};
}

export function startHelmOperationMock(reviewId: string | undefined): HelmOperationRun {
	const review = pending;
	pending = undefined;
	if (!review?.reviewId || review.reviewId !== reviewId) throw refuse("confirmationRequired", "Nothing was written. Helm operation review is missing, superseded, or already used");
	if (changed) {
		changed = false;
		throw refuse("validation", `Nothing was written. Release ${label(review.target)} changed since the review. Review the operation again.`);
	}
	submissions += 1;
	const uninstall = review.operation === "uninstall";
	const started: HelmOperationRun = {
		runId: `mock-helm-run-${submissions}`,
		target: review.target,
		operation: review.operation,
		state: "running",
		message: "Running the hooks before the objects change.",
		record: {
			revision: review.newRevision ?? review.fromRevision,
			status: uninstall ? "uninstalling" : review.operation === "install" ? "pendingInstall" : review.operation === "rollback" ? "pendingRollback" : "pendingUpgrade",
			state: "applied",
		},
		items: review.items.map(({ id, operation, target, review: state }) => ({
			id, operation, target, state: state === "unchanged" || state === "excluded" ? state : "pending",
		})),
		hooks: review.hooks.map(({ id, event, target }) => ({ id, event, target, state: "running" })),
		crds: review.crds.map(({ id, name, state }) => ({ id, name, state: state === "create" ? "pending" : "excluded" })),
		startedAt: RECORDED,
	};
	const run = script === "run-holds" ? started : finish(started, script);
	script = "completes";
	runs = [run, ...runs];
	return run;
}

function findRun(runId: string | undefined): HelmOperationRun {
	const run = runs.find((candidate) => candidate.runId === runId);
	if (!run) throw refuse("notFound", "This session has no such Helm run.");
	return run;
}

function stopRun(runId: string | undefined): HelmOperationRun {
	const run = findRun(runId);
	if (run.state !== "running") return run;
	const stopped: HelmOperationRun = {
		...run, state: "stopped", finishedAt: RECORDED,
		message: "Stopped before the later steps. The release is recorded as failed.",
		record: { ...run.record, status: "failed", state: "applied" },
		items: run.items.map((item) => isDone(item.state) ? item : { ...item, state: "notStarted" }),
		hooks: run.hooks.map((entry) => ({ ...entry, state: "applied" })),
		crds: run.crds.map((entry) => entry.state === "pending" ? { ...entry, state: "notStarted" } : entry),
	};
	runs = runs.map((candidate) => candidate === run ? stopped : candidate);
	return stopped;
}

function approve({ name, url, username }: HelmChartSourceApproval): HelmChartSource {
	if (!/^(https|oci):\/\/[^/]+/.test(url)) throw refuse("validation", "Enter an https:// repository or an oci:// registry.");
	const base = url.startsWith("oci://") ? REGISTRY : REPOSITORY;
	const source = { ...base, name, url, hasCredentials: Boolean(username) };
	sources = [...sources.filter((entry) => entry.id !== source.id), source];
	return source;
}

function source(id: string): HelmChartSource {
	const found = sources.find((entry) => entry.id === id);
	if (!found) throw refuse("validation", "Approve this chart source first.");
	return found;
}

function hold(details: HelmChartDetails): HelmChartDetails {
	held = [...held.filter((entry) => entry.digest !== details.digest), details];
	return details;
}

export function fetchHelmChartMock({ sourceId, chart: name, version }: HelmChartFetchRequest): HelmChartDetails {
	const from = source(sourceId);
	if (!VERSIONS.some((entry) => entry.version === version)) throw refuse("notFound", `${from.name} has no ${name} ${version}.`);
	return hold(chart(version, `${from.url}/${name}`));
}

export function searchHelmChartsMock({ sourceId, query = "" }: HelmChartSearchRequest) {
	const from = source(sourceId);
	if (from.kind === "registry") throw refuse("unsupportedOperation", "A registry has no chart list. Enter the chart name.");
	const charts = [{ name: "kubecove-operations", latestVersion: "0.2.0", appVersion: "1.1.0", description: "Example operations service", deprecated: false }]
		.filter((entry) => entry.name.includes(query.trim().toLowerCase()));
	return { charts, total: charts.length };
}

interface HelmOperationArgs {
	request?: object;
	confirmation?: { reviewId?: string };
}

function requestOf<T extends object>(args: HelmOperationArgs): T {
	// SAFETY: only the typed wrappers in `tauri-helm-operations.ts` invoke these commands.
	return args.request as T;
}

export const helmOperationsHandlers = {
	get_helm_operation_state: (args: HelmOperationArgs) => helmOperationStateMock(requestOf<HelmOperationRequest>(args).target),
	preview_helm_operation: (args: HelmOperationArgs) => helmOperationPreviewMock(requestOf<HelmOperationRequest>(args)),
	start_helm_operation: (args: HelmOperationArgs) => startHelmOperationMock(args.confirmation?.reviewId),
	get_helm_operation_run: (args: HelmOperationArgs) => findRun(requestOf<{ runId: string }>(args).runId),
	list_helm_operation_runs: () => runs,
	stop_helm_operation_run: (args: HelmOperationArgs) => stopRun(requestOf<{ runId: string }>(args).runId),
	list_helm_chart_sources: () => sources,
	approve_helm_chart_source: (args: HelmOperationArgs) => approve(requestOf<HelmChartSourceApproval>(args)),
	remove_helm_chart_source: (args: HelmOperationArgs) => {
		const { sourceId } = requestOf<HelmChartSourceRequest>(args);
		sources = sources.filter((entry) => entry.id !== sourceId);
		return sources;
	},
	search_helm_charts: (args: HelmOperationArgs) => searchHelmChartsMock(requestOf<HelmChartSearchRequest>(args)),
	list_helm_chart_versions: (args: HelmOperationArgs) => {
		source(requestOf<HelmChartSourceRequest>(args).sourceId);
		return VERSIONS;
	},
	fetch_helm_chart: (args: HelmOperationArgs) => fetchHelmChartMock(requestOf<HelmChartFetchRequest>(args)),
	load_helm_chart_file: (args: HelmOperationArgs) => hold(chart("0.2.0", requestOf<HelmChartFile>(args).fileName)),
};
