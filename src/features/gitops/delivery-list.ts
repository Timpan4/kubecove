import type { StatusTone } from "@/components/status-badge-styles";
import type { DeliveryListFacts, DeliveryListOwner, DeliveryProblem } from "@/lib/delivery-list-types";
import { gitOpsSelectionResource } from "@/lib/gitops-resource";
import type { ArgoApplicationSummary, FluxResourceSummary, ResourceSummary } from "@/lib/types";

// The GPUI client keeps the same model and wording in `rust/gpui/src/gitops_surface/deliveries.rs`.
//
// Failure modes the list must not have:
// 1. A denied, failed or still loading read looks like a context without deliveries.
// 2. One context's failure or delay hides another context's rows.
// 3. Rows kept from before a failed refresh look current.
// 4. The same object name in two contexts collapses into one row or one owner.
// 5. Rows are cut without saying so, or a problem is cut before a row without one.
// 6. A row without facts reads as a row without problems.

export const DELIVERY_ROW_LIMIT = 500;

export const DELIVERY_GROUPINGS = [
	{ value: "problem", label: "Problem" },
	{ value: "context", label: "Context" },
	{ value: "owner", label: "Owner" },
] as const;
export type DeliveryGrouping = (typeof DELIVERY_GROUPINGS)[number]["value"];

interface ProblemStyle {
	label: string;
	tone: StatusTone;
}
const PROBLEM_STYLES = {
	failed: { label: "Failed", tone: "error" },
	blocked: { label: "Blocked", tone: "warning" },
	unverified: { label: "Unverified", tone: "neutral" },
	held: { label: "Held", tone: "info" },
	inProgress: { label: "In progress", tone: "info" },
	noneReported: { label: "No problem reported", tone: "neutral" },
} satisfies Record<DeliveryProblem, ProblemStyle>;
const PROBLEMS: DeliveryProblem[] = ["failed", "blocked", "unverified", "held", "inProgress", "noneReported"];

export function problemStyle(problem: DeliveryProblem): ProblemStyle {
	return PROBLEM_STYLES[problem];
}

/** One finite read of one context, as its query reports it. */
export interface DeliveryRead {
	/** What was read, such as "Applications". */
	label: string;
	/** Set while the read has neither rows nor an error. */
	pending: boolean;
	/** The message of a failed read. Rows read before it stay in `items`. */
	error: string | null;
	items: ({ type: "argoApp"; item: ArgoApplicationSummary } | { type: "flux"; item: FluxResourceSummary })[];
	/** When `items` were read, in epoch milliseconds. 0 before the first read. */
	readAt: number;
}

export interface ContextDeliveries {
	context: string;
	reads: DeliveryRead[];
	/** Providers whose detection read found no installed API. */
	absent: ("Argo CD" | "Flux")[];
}

export interface DeliveryRow {
	key: string;
	context: string;
	kind: string;
	namespace: string | null;
	name: string;
	uid: string | null;
	facts: DeliveryListFacts;
	resource: ResourceSummary;
}

export interface ContextCoverage {
	context: string;
	state: "reading" | "complete" | "incomplete";
	summary: string;
	gaps: string[];
	/** The oldest read behind the rows, or 0 when nothing was read. */
	readAt: number;
}

export type DeliveryEntry =
	| { type: "group"; key: string; label: string; count: number }
	| { type: "row"; key: string; row: DeliveryRow };

const NO_FACTS: DeliveryListFacts = {
	problem: "unverified",
	reason: "This server does not report delivery facts in its lists. Open the object for its delivery trace.",
	readiness: "Not reported",
	suspension: "Not reported",
	freshness: "Not reported",
};

/** The facts an Application's own row has, which its delivery facts leave out. */
function argoFacts(app: ArgoApplicationSummary, facts: DeliveryListFacts): DeliveryListFacts {
	return {
		...facts,
		sync: app.syncStatus?.trim() ? app.syncStatus : undefined,
		workloadHealth: app.healthStatus?.trim() ? app.healthStatus : undefined,
		// Argo CD puts an Application without a project in the default one.
		owner: { kind: "AppProject", name: app.project?.trim() ? app.project : "default" },
	};
}

const plural = (count: number, one: string, many = `${one}s`) => `${count} ${count === 1 ? one : many}`;

function rowsOf({ context, reads }: ContextDeliveries): DeliveryRow[] {
	return reads.flatMap((read) => read.items.map((selection) => {
		const { item } = selection;
		const resource: ResourceSummary = { ...gitOpsSelectionResource(selection), cluster: context };
		if (item.uid) resource.uid = item.uid;
		const facts = !item.delivery ? NO_FACTS : selection.type === "argoApp" ? argoFacts(selection.item, item.delivery) : item.delivery;
		const namespace = item.namespace ?? null;
		return {
			key: JSON.stringify([context, resource.kind, namespace, item.name, item.uid ?? null]),
			context,
			kind: resource.kind,
			namespace,
			name: item.name,
			uid: item.uid ?? null,
			facts: read.error === null ? facts : { ...facts, freshness: `Earlier read, last refresh failed. ${facts.freshness}` },
			resource,
		};
	}));
}

/** What was and was not read from one context. */
export function contextCoverage(deliveries: ContextDeliveries): ContextCoverage {
	const { context, reads, absent } = deliveries;
	const count = reads.reduce((total, read) => total + read.items.length, 0);
	const gaps = reads.flatMap((read) => read.error === null ? [] : [
		`${read.label}: ${read.error}${read.items.length > 0 ? ` (showing ${read.items.length} from an earlier read)` : ""}`,
	]);
	const pending = reads.some((read) => read.pending);
	const times = reads.filter((read) => read.readAt > 0).map((read) => read.readAt);
	const nothing = absent.length === 2 ? "Argo CD and Flux not found" : plural(count, "delivery", "deliveries");
	const missing = absent.length === 1 ? `, ${absent[0]} not found` : "";
	return {
		context,
		state: gaps.length > 0 ? "incomplete" : pending ? "reading" : "complete",
		summary: pending ? `${count > 0 ? `${plural(count, "delivery", "deliveries")} so far, ` : ""}still reading` : `${nothing}${missing}`,
		gaps,
		readAt: times.length > 0 ? Math.min(...times) : 0,
	};
}

/** The line above the list. It claims completeness only when every context was read. */
export function coverageHeadline(coverage: readonly ContextCoverage[]): { complete: boolean; text: string } {
	const total = plural(coverage.length, "context");
	const incomplete = coverage.filter((context) => context.state === "incomplete").length;
	const reading = coverage.filter((context) => context.state === "reading").length;
	const parts = [
		...(incomplete > 0 ? [`${incomplete} of ${total} could not be read completely`] : []),
		...(reading > 0 ? [`${reading} of ${total} still loading`] : []),
	];
	return parts.length > 0
		? { complete: false, text: `Incomplete list: ${parts.join(", ")}.` }
		: { complete: true, text: `Read ${total}.` };
}

function compareText(left: string, right: string): number {
	return left < right ? -1 : left > right ? 1 : 0;
}

const problemRank = (row: DeliveryRow) => PROBLEMS.indexOf(row.facts.problem);

export function ownerLabel(owner: DeliveryListOwner | undefined): string {
	if (!owner) return "No owner reported";
	return `${owner.kind} ${owner.namespace ? `${owner.namespace}/` : ""}${owner.name}`;
}

function groupOf(row: DeliveryRow, grouping: DeliveryGrouping): string {
	if (grouping === "problem") return problemStyle(row.facts.problem).label;
	if (grouping === "context") return row.context;
	return `${ownerLabel(row.facts.owner)} on ${row.context}`;
}

/** Problems first, then workspace context order, then namespace, name and kind. */
export function deliveryRows(contexts: readonly ContextDeliveries[]): DeliveryRow[] {
	const order = new Map(contexts.map(({ context }, index) => [context, index]));
	return contexts.flatMap(rowsOf).sort((left, right) =>
		problemRank(left) - problemRank(right)
		|| (order.get(left.context) ?? 0) - (order.get(right.context) ?? 0)
		|| compareText(left.namespace ?? "", right.namespace ?? "")
		|| compareText(left.name, right.name)
		|| compareText(left.kind, right.kind));
}

function problemCounts(rows: readonly DeliveryRow[]): string {
	return PROBLEMS.flatMap((problem) => {
		const count = rows.filter((row) => row.facts.problem === problem).length;
		return count > 0 ? [`${count} ${problemStyle(problem).label}`] : [];
	}).join(", ");
}

export function deliveryTotals(rows: readonly DeliveryRow[]): string {
	return rows.length === 0 ? "0 deliveries" : `${plural(rows.length, "delivery", "deliveries")}: ${problemCounts(rows)}`;
}

/** Names every row left out by the limit, which cuts from the end of the worst-first order. */
export function cutNotice(rows: readonly DeliveryRow[]): string | null {
	const cut = rows.slice(DELIVERY_ROW_LIMIT);
	if (cut.length === 0) return null;
	return `Showing the worst ${DELIVERY_ROW_LIMIT} of ${rows.length} deliveries. Not shown: ${problemCounts(cut)}.`;
}

/** Group headers and rows in display order. Groups follow their worst row, contexts the workspace order. */
export function deliveryEntries(
	rows: readonly DeliveryRow[],
	grouping: DeliveryGrouping,
	contexts: readonly string[],
): DeliveryEntry[] {
	const groups = new Map<string, DeliveryRow[]>();
	for (const row of rows.slice(0, DELIVERY_ROW_LIMIT)) {
		const label = groupOf(row, grouping);
		const group = groups.get(label);
		if (group) group.push(row);
		else groups.set(label, [row]);
	}
	const ordered = [...groups];
	if (grouping === "context") ordered.sort(([left], [right]) => contexts.indexOf(left) - contexts.indexOf(right));
	return ordered.flatMap(([label, group]): DeliveryEntry[] => [
		{ type: "group", key: `group:${label}`, label, count: group.length },
		...group.map((row): DeliveryEntry => ({ type: "row", key: row.key, row })),
	]);
}

/** The separate facts of a row, in display order. Argo CD reports its last sync operation, not whether the app is ready. */
export function deliveryFacts({ kind, facts }: Pick<DeliveryRow, "kind" | "facts">): { label: string; value: string }[] {
	const argo = kind === "Application";
	return [
		{ label: "Sync", value: facts.sync ?? "Not reported" },
		{ label: argo ? "Last sync operation" : "Readiness", value: facts.readiness },
		{ label: argo ? "Automated sync" : "Suspension", value: facts.suspension },
		{ label: "Freshness", value: facts.freshness },
		{ label: "Workload health", value: facts.workloadHealth ?? "Not reported" },
	];
}

/** The accessible name of a row: its whole identity, its problem and every fact. */
export function deliveryRowLabel(row: DeliveryRow): string {
	return [
		`Open ${row.kind} ${row.name} in ${row.namespace ?? "no namespace"} on ${row.context}`,
		`UID ${row.uid ?? "not reported"}`,
		problemStyle(row.facts.problem).label,
		row.facts.reason,
		...deliveryFacts(row).map(({ label, value }) => `${label}: ${value}`),
	].join(" · ");
}
