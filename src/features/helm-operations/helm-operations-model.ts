import { LineCounter, isMap, isScalar, isSeq, parseDocument } from "yaml";
import type { StatusTone } from "@/components/status-badge-styles";
import type {
	HelmChartIdentity,
	HelmCrdOutcome,
	HelmCrdState,
	HelmHookEvent,
	HelmOperationKind,
	HelmOperationPreview,
	HelmOperationRun,
	HelmOperationTarget,
	HelmRecordOutcome,
	HelmReleaseCondition,
	HelmValueChange,
} from "@/lib/helm-operations-types";
import type { PlanItem, PlanItemOutcomeState, PlanObjectRef, PlanOperation } from "@/lib/plans-types";

export interface Label {
	label: string;
	tone: StatusTone;
}

export interface OperationText {
	/** The operation, as its button and group are named. */
	label: string;
	/** In "Review <noun>". */
	noun: string;
	confirm: string;
	description: string;
}

export const OPERATION_TEXT = {
	install: { label: "Install chart", noun: "install", confirm: "Install release", description: "Create a new release from a chart." },
	upgrade: { label: "Upgrade", noun: "upgrade", confirm: "Upgrade release", description: "Apply another chart version or other values." },
	rollback: { label: "Roll back", noun: "rollback", confirm: "Roll back release", description: "Apply the stored manifest of an earlier revision." },
	uninstall: { label: "Uninstall", noun: "uninstall", confirm: "Uninstall release", description: "Delete the objects of this release." },
} satisfies Record<HelmOperationKind, OperationText>;

export const CONDITION_LABELS = {
	notInstalled: "Not installed",
	deployed: "Deployed",
	failed: "Failed",
	pendingInstall: "Pending install",
	pendingUpgrade: "Pending upgrade",
	pendingRollback: "Pending rollback",
	uninstalling: "Uninstalling",
	uninstalled: "Uninstalled",
	superseded: "Superseded",
	unknown: "Unknown",
} satisfies Record<HelmReleaseCondition, string>;

const HOOK_EVENTS = {
	preInstall: "Pre-install",
	postInstall: "Post-install",
	preUpgrade: "Pre-upgrade",
	postUpgrade: "Post-upgrade",
	preRollback: "Pre-rollback",
	postRollback: "Post-rollback",
	preDelete: "Pre-delete",
	postDelete: "Post-delete",
} satisfies Record<HelmHookEvent, string>;

export const CRD_STATES = {
	create: { label: "Create", tone: "info" },
	kept: { label: "Kept", tone: "neutral" },
	differs: { label: "Kept, the chart has another version", tone: "warning" },
	missing: { label: "Missing, not created", tone: "warning" },
	unavailable: { label: "Not checked", tone: "warning" },
} satisfies Record<HelmCrdState, Label>;

export const OUTCOME_STATES = {
	pending: { label: "Waiting", tone: "neutral" },
	running: { label: "In progress", tone: "info" },
	applied: { label: "Applied", tone: "success" },
	unchanged: { label: "No change", tone: "neutral" },
	excluded: { label: "Kept", tone: "neutral" },
	failed: { label: "Failed", tone: "error" },
	unconfirmed: { label: "Unconfirmed", tone: "warning" },
	notStarted: { label: "Not started", tone: "neutral" },
} satisfies Record<PlanItemOutcomeState, Label>;

const CHANGES = {
	create: "Create", apply: "Update", edit: "Update", restart: "Restart", pause: "Pause", resume: "Resume",
	rollback: "Roll back", delete: "Delete", cordon: "Cordon", evict: "Evict",
} satisfies Record<PlanOperation, string>;

export const releaseName = ({ namespace, name }: Pick<HelmOperationTarget, "namespace" | "name">) => `${namespace}/${name}`;
export const objectTitle = ({ kind, namespace, name }: PlanObjectRef) => `${kind} ${namespace ? `${namespace}/` : ""}${name}`;
export const hookTitle = ({ event, target }: { event: HelmHookEvent; target: PlanObjectRef }) => `${HOOK_EVENTS[event]}: ${objectTitle(target)}`;

export function formTitle(operation: HelmOperationKind, target: Pick<HelmOperationTarget, "namespace" | "name"> | null): string {
	const { label } = OPERATION_TEXT[operation];
	return operation === "install" || !target ? label : `${label} ${releaseName(target)}`;
}

export const reviewTitle = ({ operation, target }: Pick<HelmOperationPreview, "operation" | "target">) => `Review ${OPERATION_TEXT[operation].noun} of ${releaseName(target)}`;

export function runTitle(run: Pick<HelmOperationRun, "operation" | "target" | "state">, lost: boolean): string {
	const label = run.operation === "install" ? "Install" : OPERATION_TEXT[run.operation].label;
	return `${label} ${releaseName(run.target)} ${!lost && isActiveRun(run) ? "progress" : "result"}`;
}

export function itemChange({ operation, review }: Pick<PlanItem, "operation" | "review">): Label {
	switch (review) {
		case "ready": return { label: CHANGES[operation], tone: operation === "delete" ? "error" : "info" };
		case "unchanged": return { label: "No change", tone: "neutral" };
		case "excluded": return { label: "Kept", tone: "neutral" };
		case "denied": return { label: "Denied", tone: "error" };
		case "blocked": return { label: "Blocked", tone: "error" };
		case "unavailable": return { label: "Not checked", tone: "warning" };
	}
}

/** Longer lists put the changes first and fold the objects that stay the same. */
export const FOLD_FROM = 9;

export interface ArrangedObjects<Item> {
	shown: readonly Item[];
	unchanged: readonly Item[];
}

export function arrangeObjects<Item>(items: readonly Item[], isUnchanged: (item: Item) => boolean): ArrangedObjects<Item> {
	if (items.length < FOLD_FROM) return { shown: items, unchanged: [] };
	return { shown: items.filter((item) => !isUnchanged(item)), unchanged: items.filter(isUnchanged) };
}

export const unchangedLabel = (count: number, open: boolean) => `${open ? "Hide" : "Show"} ${count} unchanged ${count === 1 ? "object" : "objects"}`;

export function valueText({ change, before, after, redacted }: HelmValueChange): string {
	if (redacted) return { added: "Added", changed: "Changed", removed: "Removed" }[change].concat(", value hidden");
	switch (change) {
		case "added": return after === undefined ? "Added" : `Added, ${after}`;
		case "removed": return before === undefined ? "Removed" : `Removed, was ${before}`;
		case "changed": return before === undefined || after === undefined ? "Changed" : `${before} → ${after}`;
	}
}

export interface Line {
	label: string;
	value: string;
}

const identity = ({ name, version }: HelmChartIdentity, named: boolean) => (named ? `${name} ${version}` : version);

export function chartLines({ chartBefore, chartAfter, chartDigest, schema, schemaMessage }: HelmOperationPreview): Line[] {
	const lines: Line[] = [];
	const renamed = chartBefore !== undefined && chartAfter !== undefined && chartBefore.name !== chartAfter.name;
	const version = [chartBefore, chartAfter].flatMap((chart) => (chart ? [identity(chart, renamed)] : []));
	if (version.length) lines.push({ label: "Version", value: version[0] === version[1] ? `${version[0]}, no change` : version.join(" → ") });
	if (chartDigest) lines.push({ label: "Digest", value: `sha256:${chartDigest}` });
	switch (schema) {
		case "passed": lines.push({ label: "Schema", value: "Values match the chart's schema" }); break;
		case "failed": lines.push({ label: "Schema", value: schemaMessage ?? "Values do not match the chart's schema" }); break;
		case "absent": lines.push({ label: "Schema", value: "The chart has none, so the values were not checked" }); break;
		case "notApplicable": break;
	}
	return lines;
}

export const isActiveRun = ({ state }: Pick<HelmOperationRun, "state">) => state === "running" || state === "stopping";

const isSettled = (state: PlanItemOutcomeState) => state === "applied" || state === "unchanged" || state === "excluded";

/** Without the backend's run nothing is known about steps that had no result yet. */
export function lostRun(run: HelmOperationRun): HelmOperationRun {
	const lost = <Outcome extends { state: PlanItemOutcomeState }>(outcome: Outcome): Outcome =>
		outcome.state === "pending" || outcome.state === "running" ? { ...outcome, state: "unconfirmed" } : outcome;
	return { ...run, record: { ...run.record, state: "unconfirmed" }, items: run.items.map(lost), hooks: run.hooks.map(lost), crds: run.crds.map(lost) };
}

/** The steps decide what is claimed. "Completed" needs every one of them, whatever the run's state says. */
export function runStatus(run: HelmOperationRun, lost = false): Label & { message: string } {
	if (lost) return { label: "Result not known", tone: "warning", message: "KubeCove no longer has this run. Check the release before you start a new review." };
	switch (run.state) {
		case "running": return { label: "Running", tone: "info", message: run.message };
		case "stopping": return { label: "Stopping", tone: "warning", message: run.message };
		case "stopped": return { label: "Stopped", tone: "warning", message: run.message };
		case "partial": return { label: "Partly done", tone: "warning", message: run.message };
		case "completed": break;
	}
	const settled = [run.record, ...run.items, ...run.hooks, ...run.crds].every(({ state }) => isSettled(state));
	return settled
		? { label: "Completed", tone: "success", message: run.message }
		: { label: "Partly done", tone: "warning", message: "Not every step has a confirmed result. Check the steps below." };
}

/** The recorded status counts only when its own write was accepted. */
export function recordLine({ revision, status, state }: HelmRecordOutcome): Label & { title: string } {
	const title = revision === undefined ? "Release" : `Revision ${revision}`;
	if (!isSettled(state)) return { title, ...OUTCOME_STATES[state] };
	const tone = status === "failed" ? "error" : status === "deployed" || status === "notInstalled" || status === "uninstalled" ? "success" : "info";
	return { title, label: CONDITION_LABELS[status], tone };
}

export const crdOutcome = ({ state }: HelmCrdOutcome) => OUTCOME_STATES[state];

export interface ValueProblem {
	/** Starts at 1. Absent when the document does not hold the value. */
	line?: number;
	/** Where the value starts and ends in the document. */
	range?: readonly [number, number];
	path: string;
	message: string;
}

/** Turns "at '/a/b': reason" lines into places in the values document. */
export function valueProblems(message: string, valuesYaml: string): ValueProblem[] {
	const lineCounter = new LineCounter();
	const { contents } = parseDocument(valuesYaml, { lineCounter, prettyErrors: false });
	const problems = [...message.matchAll(/at '([^']*)': ([^\n]+)/g)].map(([, pointer = "", reason = ""]): ValueProblem => {
		const segments = pointer.split("/").slice(1).map((segment) => segment.replaceAll("~1", "/").replaceAll("~0", "~"));
		const path = segments.join(".") || "values";
		let node: unknown = contents;
		let range: readonly [number, number] | undefined;
		for (const segment of segments) {
			if (isMap(node)) {
				const pair = node.items.find(({ key }) => String(isScalar(key) ? key.value : key) === segment);
				const start = isScalar(pair?.key) ? pair.key.range?.[0] : undefined;
				node = pair?.value;
				const end = isMap(node) || isSeq(node) || isScalar(node) ? node.range?.[1] : undefined;
				range = start === undefined ? undefined : [start, end ?? start + segment.length];
			} else if (isSeq(node)) {
				node = node.items[Number(segment)];
				const found = isMap(node) || isSeq(node) || isScalar(node) ? node.range : undefined;
				range = found ? [found[0], found[1]] : undefined;
			} else range = undefined;
			if (!range) break;
		}
		return { path, message: reason, ...(range && { range, line: lineCounter.linePos(range[0]).line }) };
	});
	return problems.length ? problems : [{ path: "values", message }];
}

export function problemText({ line, path, message }: ValueProblem): string {
	return line === undefined
		? `${path}: ${message}${path === "values" ? "" : ". It is not in this document, so it comes from the current values or the chart."}`
		: `Line ${line}, ${path}: ${message}`;
}

const LABEL = /^[a-z0-9]([-a-z0-9]*[a-z0-9])?$/;

export function releaseNameError(name: string): string | null {
	if (!name) return null;
	if (name.length > 53) return "A release name has at most 53 characters.";
	return name.split(".").every((part) => LABEL.test(part)) ? null : "Use lowercase letters, digits, hyphens and dots.";
}

export function namespaceError(namespace: string): string | null {
	return !namespace || (namespace.length <= 63 && LABEL.test(namespace)) ? null : "Use at most 63 lowercase letters, digits and hyphens.";
}

/** `MAX_FILE_ON_SERVER` in Rust. Checked here too, because the server refuses a much larger request without that message. */
export const MAX_CHART_FILE = 1_400 * 1024;

export function chartFileError({ name, size }: { name: string; size: number }): string | null {
	if (!/\.(tgz|tar\.gz)$/i.test(name)) return "Choose a packaged chart, a .tgz file.";
	return size > MAX_CHART_FILE ? "The server accepts chart files of at most 1.4 MB. Fetch a larger chart from a source." : null;
}
