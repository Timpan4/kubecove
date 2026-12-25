import type { DeliveryController, DeliveryRevision, DeliveryRevisionRole, DeliveryState, DeliveryTrace } from "@/lib/delivery-types";
import { messageFromError } from "@/lib/error-redaction";
import type { TimestampTimezone } from "@/lib/settings";
import { isAppError } from "@/lib/tauri";
import type { ResourceSummary } from "@/lib/types";
import { deliveryObjectResource, objectLabel } from "./delivery-objects";
import {
	deliveryState,
	deliveryView,
	shortHashes,
	type DeliveryBadge,
	type DeliveryBlockerView,
	type DeliveryFact,
	type DeliveryGapView,
} from "./delivery-trace";

// What two copies of a workload run and what their controllers applied, side by side.
// `rust/gpui/src/inspector/delivery_trace/compare/` says the same.

export type DeliverySideRead =
	| { kind: "loading" }
	| { kind: "failed"; message: string }
	| { kind: "read"; trace: DeliveryTrace };

/** One copy the user picked, by exact context and UID, with its own trace. */
export interface DeliveryCompareSide {
	row: ResourceSummary;
	read: DeliverySideRead;
}

export interface DeliveryStatement {
	headline: string;
	lines: string[];
}

export interface DeliverySideView {
	title: string;
	object: string;
	identity: string;
	/** Set once the trace is read. */
	state?: DeliveryState;
	loading: boolean;
	failure?: string;
	notes: string[];
	/** `badge` is set when the controller's own state is not the side's. */
	controllers: { title: string; badge?: DeliveryBadge; revisions: DeliveryFact[] }[];
	blockers: DeliveryBlockerView[];
	gaps: DeliveryGapView[];
}

export interface DeliveryComparison {
	images: DeliveryStatement;
	source: DeliveryStatement;
	sides: [DeliverySideView, DeliverySideView];
}

const REPLIED_OTHER = "The reply describes a different object, so it is not shown.";

/** Why one side has no trace. */
export function deliverySideFailure<Reason>(reason: Reason): DeliverySideRead {
	const kind = isAppError(reason) ? reason.kind : undefined;
	const message = kind === "forbidden" ? "Access denied. You have no permission to read this copy's delivery."
		: kind === "notFound" ? "Not found. This copy no longer exists."
			: kind === "cancelled" ? "The read was cancelled. Compare again to read this copy."
				: `The read failed: ${messageFromError(reason)}`;
	return { kind: "failed", message };
}

/** Accepts a trace only for the copy it was requested for. A replaced copy is a result of its own. */
export function deliverySideRead(row: ResourceSummary, trace: DeliveryTrace): DeliverySideRead {
	const { target } = trace;
	const same = trace.cluster === row.cluster && target.kind === row.kind && target.namespace === (row.namespace ?? undefined) && target.name === row.name;
	const otherUid = trace.identity === "verified" && row.uid && target.uid !== row.uid;
	return same && !otherUid ? { kind: "read", trace } : { kind: "failed", message: REPLIED_OTHER };
}

/** The context of each side, with its namespace and name when both are in one context. */
function sideNames(left: ResourceSummary, right: ResourceSummary): [string, string] {
	const name = (row: ResourceSummary) => left.cluster === right.cluster ? `${row.cluster} ${row.namespace}/${row.name}` : row.cluster;
	return [name(left), name(right)];
}

export function compareDelivery(left: DeliveryCompareSide, right: DeliveryCompareSide, timezone: TimestampTimezone): DeliveryComparison {
	const [leftName, rightName] = sideNames(left.row, right.row);
	return {
		images: compareImages([leftName, left], [rightName, right]),
		source: compareSources([leftName, left], [rightName, right]),
		sides: [sideView("This copy", left, false, timezone), sideView("Selected copy", right, true, timezone)],
	};
}

type Named = [name: string, side: DeliveryCompareSide];

function traceOf(side: DeliveryCompareSide): DeliveryTrace | null {
	return side.read.kind === "read" ? side.read.trace : null;
}

function isIdentified(trace: DeliveryTrace): boolean {
	return trace.identity === "verified" || trace.identity === "nameOnly";
}

// Images

interface ObservedContainer {
	/** Images in ready containers, with the image IDs reported for each. `undefined` is an unreported ID. */
	ready: Map<string, Set<string | undefined>>;
	/** Images whose container is not ready, with why. A Pod of the current revision speaks before an old one. */
	waiting: Map<string, { reason?: string; old: boolean }>;
}

interface Observed {
	containers: Map<string, ObservedContainer>;
	/** Every Pod was read, so an image that is absent does not run. */
	complete: boolean;
	pods: number;
}

function observe(side: DeliveryCompareSide): Observed {
	const nothing = { containers: new Map(), complete: false, pods: 0 };
	const trace = traceOf(side);
	if (!trace || !isIdentified(trace) || trace.workloads.length !== 1) return nothing;
	const [workload] = trace.workloads;
	// A Pod's trace reads its whole workload, but only that Pod is compared.
	const single = trace.target.kind === "Pod";
	const pods = single ? workload.pods.filter((pod) => pod.object.name === trace.target.name) : workload.pods;
	const containers = new Map<string, ObservedContainer>();
	const items = pods.flatMap((pod) => pod.containers.map((item) => ({ ...item, old: pod.revision === "previous" })));
	for (const { name, image, imageId, ready, reason, old } of items) {
		const container = containers.get(name) ?? { ready: new Map(), waiting: new Map() };
		containers.set(name, container);
		if (!ready) {
			if (!old || !container.waiting.has(image)) container.waiting.set(image, { reason, old });
		} else container.ready.set(image, (container.ready.get(image) ?? new Set()).add(imageId));
	}
	return { containers, complete: single ? pods.length === 1 : !workload.podsTruncated, pods: pods.length };
}

const NO_CONTAINER: ObservedContainer = { ready: new Map(), waiting: new Map() };

function runs(name: string, observed: Observed, container: ObservedContainer): string {
	const ready = [...container.ready.keys()].sort().join(" and ");
	const waiting = Array.from(container.waiting, ([image, { reason, old }]) => {
		const why = [...(reason ? [reason] : []), ...(old ? ["old revision"] : [])].join(", ");
		return `${image} not ready${why ? ` (${why})` : ""}`;
	}).sort().join(" and ");
	const partly = observed.complete ? "" : " in the Pods that were read";
	if (ready) return `${name} runs ${ready}${waiting ? `, with ${waiting}` : ""}${partly}`;
	if (waiting) return `${name} has ${waiting}${partly}`;
	if (!observed.complete) return `${name} is unverified`;
	return observed.pods === 0 ? `${name} has no Pods` : `${name} has no such container`;
}

type ImageVerdict = "different" | "digests" | "unverified" | "names" | "same";
/** The first verdict that any container has decides the headline. */
const IMAGE_VERDICTS = ["different", "digests", "unverified", "names", "same"] satisfies ImageVerdict[];

/** What an image ID names: a digest in a registry, or an image a runtime stored. Null for any other form. */
function imageIdentity(imageId: string | undefined): { registry: boolean; digest: string } | null {
	// The Docker runtime writes its name before both forms.
	const id = imageId?.replace(/^docker(?:-pullable)?:\/\//, "") ?? "";
	const at = id.lastIndexOf("@");
	const digest = id.slice(at + 1);
	if (/^sha(?:256|512):[0-9a-f]+$/.test(digest)) return { registry: at >= 0, digest };
	return at < 0 && /^[0-9a-f]{64}$/.test(digest) ? { registry: false, digest: `sha256:${digest}` } : null;
}

function digestVerdict(left: ObservedContainer, right: ObservedContainer): ImageVerdict {
	let verdict: ImageVerdict = "same";
	for (const [image, leftIds] of left.ready) {
		const [ours, theirs] = [leftIds, right.ready.get(image) ?? []].map((ids) => Array.from(ids, imageIdentity));
		const all = [...ours, ...theirs];
		// A registry digest and a bare image ID name different things, so they are not compared.
		if (all.some((id) => !id || id.registry !== all[0]?.registry)) {
			verdict = verdict === "digests" ? verdict : "names";
			continue;
		}
		const digests = (ids: typeof all) => [...new Set(ids.map((id) => id?.digest))].sort().join();
		if (digests(ours) !== digests(theirs)) verdict = "digests";
	}
	return verdict;
}

function imageVerdict(left: Observed, right: Observed, a: ObservedContainer, b: ObservedContainer): ImageVerdict {
	const missing = (from: ObservedContainer, other: Observed, there: ObservedContainer) =>
		other.complete && [...from.ready.keys()].some((image) => !there.ready.has(image));
	if (missing(a, right, b) || missing(b, left, a)) return "different";
	if (!left.complete || !right.complete || a.ready.size === 0) return "unverified";
	return digestVerdict(a, b);
}

function compareImages([leftName, left]: Named, [rightName, right]: Named): DeliveryStatement {
	const both = `${leftName} and ${rightName}`;
	if (left.read.kind === "loading" || right.read.kind === "loading") {
		return { headline: `Reading what ${both} run.`, lines: [] };
	}
	const [a, b] = [observe(left), observe(right)];
	const names = [...new Set([...a.containers.keys(), ...b.containers.keys()])].sort();
	const verdicts = names.map((name) => imageVerdict(a, b, a.containers.get(name) ?? NO_CONTAINER, b.containers.get(name) ?? NO_CONTAINER));
	const headlines = {
		different: `${both} run different images.`,
		digests: `${both} run the same image names with different digests.`,
		unverified: `It is not verified whether ${both} run the same images.`,
		names: `${both} run the same image names. Their digests could not be compared.`,
		same: `${both} run the same images.`,
	} satisfies Record<ImageVerdict, string>;
	const lines = names.map((name, index) => {
		const [inLeft, inRight] = [a.containers.get(name) ?? NO_CONTAINER, b.containers.get(name) ?? NO_CONTAINER];
		const verdict = verdicts[index];
		const text = `${name}: ${runs(leftName, a, inLeft)}; ${runs(rightName, b, inRight)}.`;
		if (verdict !== "digests") return text;
		const digests = (container: ObservedContainer) => [...new Set([...container.ready.values()].flatMap((ids) => [...ids]))]
			.map((id) => id ? shortHashes(imageIdentity(id)?.digest ?? id) : "not reported").sort().join(" and ");
		return `${text} Digests: ${digests(inLeft)} and ${digests(inRight)}.`;
	});
	return {
		headline: headlines[IMAGE_VERDICTS.find((verdict) => verdicts.includes(verdict)) ?? "unverified"],
		lines: lines.length > 0 ? lines : [`${runs(leftName, a, NO_CONTAINER)}; ${runs(rightName, b, NO_CONTAINER)}.`],
	};
}

// Sources and revisions

/** The one controller whose reports describe this copy, or why there is none. */
function soleController([name, side]: Named): { controller: DeliveryController } | { why: string } {
	const trace = traceOf(side);
	if (!trace) return { why: `the delivery of ${name} could not be read` };
	if (trace.identity === "replaced") return { why: `the copy in ${name} was replaced` };
	if (!isIdentified(trace)) return { why: `the copy in ${name} could not be read` };
	if (trace.claimsConflict || trace.claims.length > 1) return { why: `${trace.claims.length} controllers claim the copy in ${name}` };
	const [claim] = trace.claims;
	if (!claim) return { why: `no Argo CD or Flux claim was found on the copy in ${name}` };
	const [controller] = trace.controllers;
	const owner = `${claim.kind} ${claim.name}`;
	if (!controller) return { why: `${owner} in ${name} could not be read` };
	if (claim.confirmation !== "confirmed" || controller.destination.state !== "sameCluster") {
		return { why: `${owner} is not confirmed to manage the copy in ${name}` };
	}
	return { controller };
}

interface Source {
	label: string;
	path?: string;
	target?: string;
	/** The field of a Flux ref that sets `target`: a branch and a tag can have one name. */
	selector?: string;
}

/** The controller's sources, or null when they were not all read. */
function sourcesOf(controller: DeliveryController): Source[] | null {
	const { sources } = controller;
	if (sources.length === 0 || sources.some(({ object, label }) => object && label === objectLabel(object))) return null;
	const target = (index: number): Pick<Source, "target" | "selector"> => {
		const configured = controller.revisions.find((revision) => revision.role === "configured" && (revision.sourceIndex ?? 0) === index);
		if (!configured) return {};
		const { value, evidence: { field, object } } = configured;
		// Without a ref, Flux follows a default branch, or a default tag of an OCI repository.
		if (field === "spec.ref") return { target: value, selector: object.kind === "OCIRepository" ? "tag" : "branch" };
		return { target: value, selector: field.startsWith("spec.ref.") ? field.slice("spec.ref.".length) : undefined };
	};
	// Flux names a chart and its repository apart, and Argo CD names them together.
	if (sources.length === 2 && sources[0].object?.kind === "HelmChart" && sources[1].object?.kind === "HelmRepository") {
		return [{ label: `${sources[1].label} (chart ${sources[0].label})`, ...target(0) }];
	}
	// A chart repository without its chart does not say what is applied.
	if (sources.some(({ object }) => object?.kind === "HelmRepository")) return null;
	return sources.map(({ label, path }, index) => ({ label, path: path?.replace(/^\.\//, "").replace(/\/$/, "") || undefined, ...target(index) }));
}

function trimAddress(label: string): string {
	return label.replace(/\/+$/, "").replace(/\.git$/, "");
}

/** Addresses that may name the same repository over another transport, port or login. */
function addressKeys({ label }: Source): string[] {
	const [address, chart] = label.toLowerCase().replace(/ \(values only\)$/, "").replace(/\)$/, "").split(" (chart ");
	const plain = trimAddress(address.replace(/^[a-z0-9+.-]+:\/\//, "").replace(/^[^/@]*@/, "").replace(/^([^/:]+):(?:\d+(?=\/))?\/?/, "$1/"));
	return chart ? [plain, `${plain}/${chart}`] : [plain];
}

function describeSources(name: string, sources: Source[]): string {
	return `${name} follows ${sources.map(({ label, path, target }) => `${label}${target ? ` at ${target}` : ""}${path ? `, path ${path}` : ""}`).join(" and ")}.`;
}

/** What a revision identifies, whichever controller wrote it: `main@sha1:6f2d1c8` names commit `6f2d1c8`. */
function revisionKey(value: string): string {
	return value.slice(value.lastIndexOf("@") + 1).replace(/^sha1:/, "").replace(/^.+\/(?=[0-9a-f]{40}$)/, "");
}

/** The controller's revisions for one role by source, or null when it does not report every source. */
function revisionsOf(controller: DeliveryController, role: DeliveryRevisionRole): string[] | null {
	const revisions = revisionsReported(controller, role);
	// A report for earlier sources has no index, so its revisions belong to none of these.
	return revisions?.every(({ sourceIndex }, index) => sourceIndex === index) ? revisions.map(({ value }) => revisionKey(value)) : null;
}

/** One revision per source for one role, or null. They can be from earlier sources. */
function revisionsReported(controller: DeliveryController, role: DeliveryRevisionRole): DeliveryRevision[] | null {
	const revisions = controller.revisions
		.filter((revision) => revision.role === role)
		.sort((a, b) => (a.sourceIndex ?? 0) - (b.sourceIndex ?? 0));
	// Flux applies the artifact of its first source. Argo CD reports a revision per source.
	const expected = controller.provider === "argo" ? controller.sources.length : 1;
	return expected > 0 && revisions.length === expected ? revisions : null;
}

function sameValues(left: string[] | null, right: string[] | null): boolean {
	return left !== null && right !== null && left.length === right.length && left.every((value, index) => value === right[index]);
}

const NOT_BEHIND = "Neither side can be called behind.";

function compareSources(left: Named, right: Named): DeliveryStatement {
	const [[leftName, leftSide], [rightName, rightSide]] = [left, right];
	if (leftSide.read.kind === "loading" || rightSide.read.kind === "loading") {
		return { headline: "Revisions are compared once both copies are read.", lines: [] };
	}
	const [a, b] = [soleController(left), soleController(right)];
	const [leftSources, rightSources] = [a, b].map((side) => "controller" in side ? sourcesOf(side.controller) : null);
	const described = [
		...(leftSources ? [describeSources(leftName, leftSources)] : []),
		...(rightSources ? [describeSources(rightName, rightSources)] : []),
	];
	const unknown = (why: string): DeliveryStatement =>
		({ headline: NOT_BEHIND, lines: [`It is unknown whether both follow the same source: ${why}.`, ...described] });
	const reasons = [a, b].flatMap((side) => "why" in side ? [side.why] : []);
	if ("why" in a || "why" in b) return unknown(reasons.join(", and "));
	if (!leftSources || !rightSources) {
		const names = [...(leftSources ? [] : [leftName]), ...(rightSources ? [] : [rightName])];
		return unknown(`the source of ${names.join(" and ")} could not be read`);
	}
	const sameAddress = leftSources.length === rightSources.length
		&& leftSources.every(({ label }, index) => trimAddress(label) === trimAddress(rightSources[index].label));
	if (!sameAddress) {
		const keys = new Set(leftSources.flatMap(addressKeys));
		if (rightSources.flatMap(addressKeys).some((key) => keys.has(key))) return unknown("their sources overlap but are not identical");
		return { headline: `The sources differ. ${NOT_BEHIND}`, lines: described };
	}
	if (leftSources.some(({ target }) => !target) || rightSources.some(({ target }) => !target)) {
		return unknown("a source does not say which revision it follows");
	}
	if (leftSources.some(({ target }, index) => target !== rightSources[index].target)) {
		return { headline: `Both use the same source but follow different targets. ${NOT_BEHIND}`, lines: described };
	}
	const selected = leftSources.findIndex(({ selector }, index) => selector && rightSources[index].selector && selector !== rightSources[index].selector);
	if (selected >= 0) {
		const chosen = `The target is a ${leftSources[selected].selector} in ${leftName} and a ${rightSources[selected].selector} in ${rightName}.`;
		return { headline: `Both use the same source but follow different targets. ${NOT_BEHIND}`, lines: [chosen, ...described] };
	}
	return compareRevisions(left, right, a.controller, b.controller, leftSources, rightSources);
}

/** Orders two controllers that follow one source. Commits have no order of their own, so only an available revision that one side applied and the other did not proves a lag. */
function compareRevisions(
	[leftName]: Named,
	[rightName]: Named,
	left: DeliveryController,
	right: DeliveryController,
	leftSources: Source[],
	rightSources: Source[],
): DeliveryStatement {
	const lines = [`Both follow ${leftSources.map(({ label, target }) => `${label} at ${target}`).join(" and ")}.`];
	if (leftSources.some(({ path }, index) => path !== rightSources[index].path)) {
		const paths = (sources: Source[]) => sources.map(({ path }) => path ?? "the root").join(" and ");
		lines.push(`Their paths differ: ${paths(leftSources)} in ${leftName}, ${paths(rightSources)} in ${rightName}.`);
	}
	const [leftApplied, rightApplied] = [revisionsOf(left, "applied"), revisionsOf(right, "applied")];
	const short = (values: string[]) => values.map(shortHashes).join(" and ");
	if (!leftApplied || !rightApplied) {
		const without = [...(leftApplied ? [] : [{ name: leftName, side: left }]), ...(rightApplied ? [] : [{ name: rightName, side: right }])];
		const reported = ({ side }: { side: DeliveryController }) => revisionsReported(side, "applied") !== null;
		const names = (sides: typeof without) => sides.map(({ name }) => name).join(" and ");
		const [earlier, missing] = [without.filter(reported), without.filter((side) => !reported(side))];
		return {
			headline: NOT_BEHIND,
			lines: [
				...(missing.length > 0 ? [`No complete applied revision is reported for ${names(missing)}.`] : []),
				...(earlier.length > 0 ? [`The applied revision of ${names(earlier)} may be from an earlier source.`] : []),
				...lines,
			],
		};
	}
	if (sameValues(leftApplied, rightApplied)) return { headline: `Both last applied ${short(leftApplied)}.`, lines };
	// Argo CD does not sync a commit that changes nothing in the Application, so a delivered one can have an available revision that it never applied.
	const waits = ({ provider, state }: DeliveryController) => provider !== "argo" || state !== "delivered";
	const leftMatches = sameValues(revisionsOf(left, "available"), rightApplied);
	const rightMatches = sameValues(revisionsOf(right, "available"), leftApplied);
	const [leftBehind, rightBehind] = [leftMatches && waits(left), rightMatches && waits(right)];
	if (leftMatches !== rightMatches && !leftBehind && !rightBehind) {
		const [settled, other, revision] = leftMatches ? [leftName, rightName, rightApplied] : [rightName, leftName, leftApplied];
		return { headline: NOT_BEHIND, lines: [`${other} applied ${short(revision)}. Argo CD found nothing to sync at it in ${settled}.`, ...lines] };
	}
	if (leftBehind === rightBehind) {
		return { headline: NOT_BEHIND, lines: ["The applied revisions differ, but the evidence does not show which is newer.", ...lines] };
	}
	const [behind, ahead, applied] = leftBehind ? [leftName, rightName, rightApplied] : [rightName, leftName, leftApplied];
	return {
		headline: `${behind} is behind ${ahead}.`,
		lines: [`${ahead} applied ${short(applied)}. It is available to ${behind} but not applied there.`, ...lines],
	};
}

// Sides

const NOT_REPORTED: Pick<DeliveryFact, "value" | "evidence"> = { value: "Not reported", evidence: [] };

function sideView(role: string, { row, read }: DeliveryCompareSide, openTarget: boolean, timezone: TimestampTimezone): DeliverySideView {
	const trace = read.kind === "read" ? read.trace : null;
	const uid = row.uid ?? trace?.target.uid;
	const base: DeliverySideView = {
		title: `${role} · ${row.cluster}`,
		object: `${row.kind} ${row.namespace ? `${row.namespace}/` : ""}${row.name}`,
		identity: uid ? `UID ${uid}` : "Matched by name only. No UID was available to verify this object.",
		loading: read.kind === "loading",
		failure: read.kind === "failed" ? read.message : undefined,
		notes: [],
		controllers: [],
		blockers: [],
		gaps: [],
	};
	if (!trace) return base;
	const view = deliveryView(trace, timezone);
	const raw = trace.controllers.flatMap((controller) => controller.blockers);
	const runsReady = isIdentified(trace) && trace.workloads.some((workload) => workload.pods.some((pod) => pod.ready));
	const notes = trace.controllers.length === 0 ? [trace.summary] : [];
	if (trace.claimsConflict) notes.push("More than one controller claims this object. Each can overwrite the other.");
	for (const claim of trace.claims) {
		if (claim.confirmation === "notReported") notes.push(`${objectLabel(claim)} does not list this object.`);
		if (claim.confirmation === "unknown") notes.push(`Whether ${objectLabel(claim)} lists this object could not be checked.`);
	}
	if (trace.state === "unverified" && runsReady) notes.push("Ready Pods do not prove that a revision was delivered.");
	return {
		...base,
		state: trace.state,
		notes,
		// Only a controller's own section has a badge. Its parents have a section without one.
		controllers: view.sections.filter((section) => section.badge).map(({ title, badge, facts }) => ({
			title,
			badge: trace.controllers.length > 1 || badge?.label !== deliveryState(trace.state).label ? badge : undefined,
			revisions: ["Applied", "Available"].flatMap((label) => {
				const found = facts.filter((fact) => fact.label === label || fact.label.startsWith(`${label}, source `));
				return found.length > 0 ? found : [{ label, ...NOT_REPORTED }];
			}),
		})),
		blockers: view.blockers.map((blocker, index) => {
			// Without a label the object is the trace's own target. The selected copy is not open yet.
			if (!openTarget || blocker.inspectLabel) return blocker;
			const { inspect } = raw[index];
			return { ...blocker, inspect: deliveryObjectResource(inspect), inspectLabel: `Inspect ${objectLabel(inspect)}` };
		}),
		gaps: view.gaps,
	};
}
