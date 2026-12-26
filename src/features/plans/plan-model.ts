import type { StatusTone } from "@/components/status-badge-styles";
import type { NodeDrainOptions, PlanItem, PlanItemOutcome, PlanItemOutcomeState, PlanItemReviewState, PlanKind, PlanObjectRef, PlanOperation, PlanPreview, PlanRun } from "@/lib/plans-types";

interface Label {
	label: string;
	tone: StatusTone;
}

const OPERATIONS = {
	create: "Create", apply: "Apply", edit: "Edit", restart: "Restart", pause: "Pause", resume: "Resume",
	rollback: "Roll back", delete: "Delete", cordon: "Cordon", evict: "Evict",
} satisfies Record<PlanOperation, string>;

export const REVIEW_STATES = {
	ready: { label: "Ready", tone: "success" },
	unchanged: { label: "No change", tone: "neutral" },
	excluded: { label: "Left alone", tone: "neutral" },
	denied: { label: "Denied", tone: "error" },
	blocked: { label: "Blocked", tone: "error" },
	unavailable: { label: "Not checked", tone: "warning" },
} satisfies Record<PlanItemReviewState, Label>;

export const OUTCOME_STATES = {
	pending: { label: "Waiting", tone: "neutral" },
	running: { label: "In progress", tone: "info" },
	applied: { label: "Applied", tone: "success" },
	unchanged: { label: "No change", tone: "neutral" },
	/** The review left it out, by choice or because it was not ready. */
	excluded: { label: "Not sent", tone: "neutral" },
	failed: { label: "Failed", tone: "error" },
	unconfirmed: { label: "Unconfirmed", tone: "warning" },
	notStarted: { label: "Not started", tone: "neutral" },
} satisfies Record<PlanItemOutcomeState, Label>;

export const isActiveRun = ({ state }: PlanRun) => state === "running" || state === "stopping";

export const objectTitle = ({ kind, namespace, name }: PlanObjectRef) => `${kind} ${namespace ? `${namespace}/` : ""}${name}`;
export const itemTitle = ({ operation, target }: Pick<PlanItem, "operation" | "target">) => `${OPERATIONS[operation]} ${objectTitle(target)}`;
const plural = (count: number, one: string, many: string) => `${count} ${count === 1 ? one : many}`;
const objects = (count: number) => plural(count, "object", "objects");

export function planScope(items: readonly { target: PlanObjectRef }[]): string {
	const names = [...new Set(items.flatMap(({ target }) => target.namespace ? [target.namespace] : []))].sort();
	const parts = [];
	if (names.length) {
		const more = names.length > 3 ? ` and ${names.length - 3} more` : "";
		parts.push(`${names.length === 1 ? "Namespace" : "Namespaces"} ${names.slice(0, 3).join(", ")}${more}`);
	}
	if (items.some(({ target }) => !target.namespace)) parts.push("Cluster-scoped objects");
	return parts.join(" · ") || "No objects";
}

export function dataLoss({ items }: PlanPreview): string | undefined {
	const affected = items.flatMap((item) => {
		if (item.review !== "ready" || item.operation !== "evict") return [];
		const notice = item.notices.find((text) => text.includes("emptyDir"));
		return notice ? [`${objectTitle(item.target)}: ${notice}`] : [];
	});
	return affected.length > 1 ? `${affected[0]} Additional affected Pods: ${affected.length - 1}.` : affected[0];
}

/** The confirm button says how many objects change. Only ready items are sent. */
export function confirmLabel({ kind, items }: PlanPreview): string {
	const ready = items.filter(({ review }) => review === "ready");
	const count = ready.length;
	if (kind === "nodeDrain") {
		const evicted = ready.filter(({ operation }) => operation === "evict").length;
		const cordons = evicted < count;
		if (!evicted) return "Cordon Node";
		const evict = `evict ${plural(evicted, "Pod", "Pods")}`;
		return cordons ? `Cordon Node and ${evict}` : `E${evict.slice(1)}`;
	}
	const operations = new Set(ready.map(({ operation }) => operation));
	const [only] = operations;
	if (operations.size === 1 && only) return `${OPERATIONS[only]} ${objects(count)}`;
	return `${kind === "manifests" ? "Apply" : "Change"} ${objects(count)}`;
}

export const isDestructive = ({ items }: PlanPreview) => items.some(({ review, operation }) => review === "ready" && (operation === "delete" || operation === "evict"));

function countStates<State extends string>(items: readonly State[], labels: Record<State, Label>, order: readonly State[]): string {
	const counts = new Map<State, number>();
	for (const state of items) counts.set(state, (counts.get(state) ?? 0) + 1);
	return order.flatMap((state) => {
		const count = counts.get(state);
		return count ? [`${count} ${labels[state].label.toLowerCase()}`] : [];
	}).join(", ");
}

const REVIEW_ORDER = ["ready", "unchanged", "excluded", "denied", "blocked", "unavailable"] as const;
const OUTCOME_ORDER = ["applied", "unchanged", "excluded", "failed", "unconfirmed", "running", "pending", "notStarted"] as const;

export const reviewSummary = ({ items }: PlanPreview) => countStates(items.map(({ review }) => review), REVIEW_STATES, REVIEW_ORDER);

/** Some objects are left out although the rest can run. */
export const leavesOut = ({ reviewId, items }: PlanPreview) => reviewId !== undefined && items.some(({ review }) => review === "denied" || review === "blocked" || review === "unavailable");

function isGitOps({ apiVersion }: PlanObjectRef) {
	const [group = ""] = apiVersion.split("/");
	return group === "argoproj.io" || group.endsWith(".toolkit.fluxcd.io");
}

/** What the review says about one object besides its effect, in reading order. */
export function itemNotes({ reason, managedBy, origin, partialReason, notices }: PlanItem): string[] {
	return [
		...(reason ? [reason] : []),
		...(managedBy ? [isGitOps(managedBy)
			? `Managed by ${objectTitle(managedBy)}. It can overwrite this change. Change its source to keep it.`
			: `Owner: ${objectTitle(managedBy)}`] : []),
		...(origin ? [`From ${origin.path}${origin.line === undefined ? "" : `, line ${origin.line}`}`] : []),
		...(partialReason ? [`This preview is not complete. ${partialReason}`] : []),
		...notices,
	];
}

/** Absent when the review has nothing to compare. A missing side counts as empty only for a create or a delete. */
export function itemDiff({ operation, beforeYaml, afterYaml }: PlanItem): { before: string; after: string } | null {
	if (beforeYaml !== undefined && afterYaml !== undefined) return { before: beforeYaml, after: afterYaml };
	if (afterYaml !== undefined && (operation === "create" || operation === "apply")) return { before: "", after: afterYaml };
	if (beforeYaml !== undefined && operation === "delete") return { before: beforeYaml, after: "" };
	return null;
}

/** Without the backend's run nothing is known about objects that had no result yet. */
export function lostRunItems(items: readonly PlanItemOutcome[]): PlanItemOutcome[] {
	return items.map((item) => item.state === "pending" || item.state === "running"
		? { ...item, state: "unconfirmed", message: undefined }
		: item);
}

export interface RunSummary {
	title: string;
	tone: StatusTone;
	counts: string;
}

/** The items decide what is claimed. "Completed" needs every item to be settled, whatever the state says. */
export function runSummary({ state }: Pick<PlanRun, "state">, items: readonly PlanItemOutcome[], lost = false): RunSummary {
	const states = items.map((item) => item.state);
	const counts = countStates(states, OUTCOME_STATES, OUTCOME_ORDER);
	const has = (wanted: PlanItemOutcomeState) => states.includes(wanted);
	if (lost) return { title: "Result not known", tone: "warning", counts };
	if (state === "running") return { title: "In progress", tone: "info", counts };
	if (state === "stopping") return { title: "Stopping after the current object", tone: "warning", counts };
	if (has("unconfirmed")) return { title: "Some results are unconfirmed", tone: "warning", counts };
	if (state === "stopped") return { title: "Stopped before the end", tone: "warning", counts };
	const settled = states.every((item) => item === "applied" || item === "unchanged" || item === "excluded");
	if (state === "completed" && settled) return { title: "Completed", tone: "success", counts };
	return has("applied")
		? { title: "Partly applied", tone: "warning", counts }
		: { title: "Nothing was applied", tone: "error", counts };
}

const SUBJECTS = {
	manifests: "manifests", nodeDrain: "Node drain", gitOpsDefinition: "definition change", gitOpsAdministration: "administration change",
} satisfies Record<Exclude<PlanKind, "bulkAction">, string>;

/** A noun phrase for titles, such as "bulk restart". */
export function planSubject(plan: Pick<PlanPreview, "kind"> & { items: readonly Pick<PlanItem, "operation">[] }): string {
	if (plan.kind !== "bulkAction") return SUBJECTS[plan.kind];
	const [first] = plan.items;
	return first ? `bulk ${OPERATIONS[first.operation].toLowerCase()}` : "bulk action";
}

export interface DrainForm {
	ignoreDaemonSets: boolean;
	deleteEmptyDirData: boolean;
	evictUnmanaged: boolean;
	gracePeriod: string;
	podTimeout: string;
}

/** DaemonSet Pods stay in place either way, so that choice starts on. The two that lose something start off. */
export const DRAIN_DEFAULTS: DrainForm = { ignoreDaemonSets: true, deleteEmptyDirData: false, evictUnmanaged: false, gracePeriod: "", podTimeout: "" };
// ADR 0046: a grace period of 0 is a forced delete, and a Pod is waited for at most an hour.
const MAX_GRACE_SECONDS = 86_400;
const MAX_POD_TIMEOUT_SECONDS = 3600;

/** An empty field keeps the default, so it is left out of the request. */
export function drainOptions(form: DrainForm): { options: NodeDrainOptions; error: null } | { options: null; error: string } {
	const seconds = (text: string, most: number) => {
		const value = text.trim();
		if (!value) return undefined;
		const number = /^\d+$/.test(value) ? Number(value) : Number.NaN;
		return number >= 1 && number <= most ? number : null;
	};
	const grace = seconds(form.gracePeriod, MAX_GRACE_SECONDS);
	const timeout = seconds(form.podTimeout, MAX_POD_TIMEOUT_SECONDS);
	if (grace === null) return { options: null, error: `Grace period must be a whole number of seconds from 1 to ${MAX_GRACE_SECONDS}.` };
	if (timeout === null) return { options: null, error: `Wait per Pod must be a whole number of seconds from 1 to ${MAX_POD_TIMEOUT_SECONDS}.` };
	const { ignoreDaemonSets, deleteEmptyDirData, evictUnmanaged } = form;
	return {
		options: {
			ignoreDaemonSets, deleteEmptyDirData, evictUnmanaged,
			...(grace !== undefined && { gracePeriodSeconds: grace }),
			...(timeout !== undefined && { podTimeoutSeconds: timeout }),
		},
		error: null,
	};
}
