import type {
	DeliveryBasis,
	DeliveryBlocker,
	DeliveryBlockerKind,
	DeliveryClaim,
	DeliveryClaimConfirmation,
	DeliveryContainer,
	DeliveryController,
	DeliveryEvidence,
	DeliveryGap,
	DeliveryGapReason,
	DeliveryObjectRef,
	DeliveryRevisionRole,
	DeliveryRollout,
	DeliveryState,
	DeliveryTrace,
	DeliveryWorkload,
} from "@/lib/delivery-types";
import type { ResourceSummary } from "@/lib/types";
import type { TimestampTimezone } from "@/lib/settings";
import { formatExactTimestamp } from "@/components/timestamp-format";
import type { ChipVariant } from "./constants";
import { lineageSection, otherClaims, sourceRole, statusLabel } from "./delivery-lineage";
import { deliveryObjectResource, isGitOpsObject, objectLabel, sameObject } from "./delivery-objects";

// The text of the Delivery section. `rust/gpui/src/inspector/delivery_trace/model.rs` says the same.

const MANAGED_WORKLOAD_LIMIT = 10;
const EVIDENCE_POD_LIMIT = 3;

/** A timestamp that always names its zone, because a hold's end is read by people in several. */
export function zonedTimestamp(value: string, timezone: TimestampTimezone): string {
	const text = formatExactTimestamp(value, timezone);
	if (!text || timezone === "utc") return text ?? value;
	const minutes = -new Date(value).getTimezoneOffset();
	const pad = (part: number) => String(part).padStart(2, "0");
	const size = Math.abs(minutes);
	return `${text} UTC${minutes < 0 ? "-" : "+"}${pad(Math.floor(size / 60))}:${pad(size % 60)}`;
}

const STATES = {
	delivered: ["Delivered", "success"],
	held: ["Held", "neutral"],
	blocked: ["Blocked", "warning"],
	failed: ["Failed", "error"],
	progressing: ["Progressing", "neutral"],
	unverified: ["Unverified", "neutral"],
} satisfies Record<DeliveryState, [string, ChipVariant]>;

export interface DeliveryBadge {
	label: string;
	tone: ChipVariant;
}

export function deliveryState(state: DeliveryState): DeliveryBadge {
	const [label, tone] = STATES[state];
	return { label, tone };
}

const BASES = {
	controllerReport: "Controller report",
	liveObservation: "Live observation",
	declared: "Declared",
	inferred: "Inferred by KubeCove",
} satisfies Record<DeliveryBasis, string>;

function evidenceLine({ basis, object, field, recordedAt }: DeliveryEvidence, time: (value: string) => string): string {
	return [BASES[basis], objectLabel(object), field, ...(recordedAt ? [`recorded ${time(recordedAt)}`] : [])].join(" · ");
}

const BLOCKERS = {
	syncWindow: "sync window",
	manualSync: "manual sync",
	suspended: "suspended",
	dependency: "Blocked by a dependency",
	source: "Blocked by a source",
	reconcile: "Controller failed",
	rollout: "Rollout failed",
} satisfies Record<DeliveryBlockerKind, string>;

/** The same blockers on a controller with no change known to wait. None of them is the reason for its state. */
const IDLE_BLOCKERS = new Map<DeliveryBlockerKind, string>([
	["dependency", "Dependency"],
	["source", "Source"],
]);

/** Whether a blocker stops nothing known. A failed rollout is live evidence, so it always counts. */
function isIdle({ kind }: DeliveryBlocker, { state }: DeliveryController): boolean {
	return kind !== "rollout" && (state === "unverified" || state === "delivered");
}

function blockerTitle({ kind, intentional }: DeliveryBlocker, idle: boolean): string {
	const label = (idle && IDLE_BLOCKERS.get(kind)) || BLOCKERS[kind];
	if (intentional && !idle) return `Held on purpose · ${label.toLowerCase()}`;
	return `${label.charAt(0).toUpperCase()}${label.slice(1)}`;
}

export interface DeliveryBlockerView {
	title: string;
	/** A hold someone configured, or a blocker that stops nothing known. Not shown as an error. */
	neutral: boolean;
	message: string;
	/** Another section states the cause that `message` names. */
	elsewhere: boolean;
	/** What the title cannot say: whose blocker it is, or that no change is known to wait. */
	note?: string;
	/** Names the object to inspect, also when it cannot be opened. */
	inspectLabel?: string;
	/** Null when the object is already open, has no page, or lives in an unverified cluster. */
	inspect: ResourceSummary | null;
	nextEligibleAt?: string;
	evidence: string[];
}

/** The full text behind a short form, for the copy button beside it. */
export interface DeliveryCopy {
	label: string;
	value: string;
}

export interface DeliveryFact {
	label: string;
	value: string;
	note?: string;
	/** Set when `value` or `note` is a short form. */
	copyValue?: DeliveryCopy;
	copyNote?: DeliveryCopy;
	evidence: string[];
	/** The object `value` names, when it can be opened. */
	open?: { label: string; resource: ResourceSummary };
}

export interface DeliverySection {
	title: string;
	badge?: DeliveryBadge;
	open?: DeliveryFact["open"];
	note?: string;
	facts: DeliveryFact[];
}

export interface DeliveryGapView {
	reason: string;
	message: string;
	object?: string;
}

const GAPS = {
	denied: "Access denied",
	missing: "Not found",
	unavailable: "Unavailable",
	truncated: "Incomplete",
	notReported: "Not reported",
} satisfies Record<DeliveryGapReason, string>;

const CONFIRMATIONS = {
	confirmed: "The controller lists this object.",
	notReported: "The controller does not list this object.",
	unknown: "The controller's report could not be checked.",
} satisfies Record<DeliveryClaimConfirmation, string>;

const ROLLOUTS = {
	complete: "Complete",
	progressing: "Progressing",
	failed: "Failed",
	unknown: "Unknown",
} satisfies Record<DeliveryRollout, string>;

const REVISIONS = {
	configured: "Configured",
	available: "Available",
	attempted: "Attempted",
	applied: "Applied",
} satisfies Record<DeliveryRevisionRole, string>;

const PROVIDERS = { argo: "Argo CD", flux: "Flux" } as const;

/** Commit hashes and digests cut to a length that still tells them apart. The full text is copied. */
export function shortHashes(text: string): string {
	// A whole word, so a name that only contains hex digits stays as it is. A full stop can end it.
	return text.replace(/[\w.-]+/g, (word) => {
		const [, hash, end] = /^([0-9a-f]{40}|[0-9a-f]{64}|[0-9a-f]{128})(\.*)$/i.exec(word) ?? [];
		return hash ? `${hash.slice(0, hash.length === 40 ? 8 : 12)}${end}` : word;
	});
}

/** `copy` only when the short form left something out. */
function copyOf(label: string, value: string): DeliveryCopy | undefined {
	return shortHashes(value) === value ? undefined : { label, value };
}

export interface DeliveryView {
	blockers: DeliveryBlockerView[];
	/** Competing claims come first, because a conflict explains the state. */
	sections: DeliverySection[];
	gaps: DeliveryGapView[];
}

/** The trace's sentence, without the cause at its end, which the blocker's own card states. */
export function deliverySummary({ summary, controllers }: DeliveryTrace): string {
	const causes = controllers.flatMap(({ blockers }) => blockers.map(({ message }) => ` ${message.replace(/\.+$/, "")}.`));
	const stated = causes.find((cause) => summary.endsWith(cause));
	return stated ? summary.slice(0, -stated.length) : summary;
}

/** Everything the section shows below the summary, with each fact's exact object and field. */
export function deliveryView(trace: DeliveryTrace, timezone: TimestampTimezone, elsewhere: (blocker: DeliveryBlocker) => boolean = () => false): DeliveryView {
	const time = (value: string) => zonedTimestamp(value, timezone);
	// An unverified destination's objects live in a cluster KubeCove cannot name, so a same-named
	// object in this context would be the wrong one.
	const resourceFor = (ref: DeliveryObjectRef, controller?: DeliveryController) =>
		sameObject(ref, trace.target) || (controller?.destination.state === "unverified" && !isGitOpsObject(ref))
			? null
			: deliveryObjectResource(ref);
	const openFor = (ref: DeliveryObjectRef, controller?: DeliveryController): Pick<DeliveryFact, "open"> => {
		const resource = resourceFor(ref, controller);
		return resource ? { open: { label: `Open ${objectLabel(ref)}`, resource } } : {};
	};
	const line = (evidence: DeliveryEvidence) => evidenceLine(evidence, time);
	const claimFact = (label: string, claim: DeliveryClaim): DeliveryFact => ({
		label,
		value: objectLabel(claim),
		note: CONFIRMATIONS[claim.confirmation],
		evidence: [line(claim.evidence)],
	});

	function controllerSection(controller: DeliveryController): DeliverySection {
		const { destination, sources, managedWorkloads, lineage } = controller;
		const several = sources.length > 1;
		const shown = managedWorkloads.slice(0, MANAGED_WORKLOAD_LIMIT);
		const hidden = managedWorkloads.length - shown.length;
		return {
			title: `${PROVIDERS[controller.provider]} ${objectLabel(controller.object)}`,
			badge: controllerBadge(controller.state, trace.state),
			...openFor(controller.object),
			facts: [
				...controller.revisions.map((revision) => ({
					label: `${REVISIONS[revision.role]}${several && revision.sourceIndex !== undefined ? `, source ${revision.sourceIndex + 1}` : ""}`,
					value: shortHashes(revision.value),
					copyValue: copyOf("revision", revision.value),
					evidence: [line(revision.evidence)],
				})),
				{
					label: "Destination",
					value: `${destination.label}${destination.namespace ? `, namespace ${destination.namespace}` : ""}`,
					note: destination.state === "unverified"
						? "Unverified. No context is known to be this cluster, so its live objects are not read or opened."
						: controller.provider === "argo" ? "The cluster this controller runs in." : undefined,
					evidence: [line(destination.evidence)],
				},
				...sources.map((source, index) => {
					const role = sourceRole(lineage?.sourceRoles.find(({ sourceIndex }) => sourceIndex === index), line);
					return {
						label: several ? `Source ${index + 1}` : "Source",
						value: `${source.label}${source.path ? `, path ${source.path}` : ""}`,
						note: role.note,
						evidence: [`${BASES.declared} · ${objectLabel(source.object ?? controller.object)}`, ...role.evidence],
						...(source.object && openFor(source.object)),
					};
				}),
				...controller.statuses.map((status) => ({
					label: statusLabel(status),
					value: status.value,
					note: status.message && shortHashes(status.message),
					copyNote: status.message ? copyOf("message", status.message) : undefined,
					evidence: [line(status.evidence)],
				})),
				...otherClaims(controller).map((claim) => claimFact("Managed by", claim)),
				...shown.map((workload) => ({
					label: "Manages",
					value: objectLabel(workload),
					evidence: [`${BASES.controllerReport} · by name`],
					...openFor(workload, controller),
				})),
				...(hidden > 0 ? [{ label: "Manages", value: `${hidden} more ${hidden === 1 ? "workload" : "workloads"}`, evidence: [`${BASES.controllerReport} · not listed here`] }] : []),
			],
		};
	}

	function blockerView(controller: DeliveryController, blocker: DeliveryBlocker): DeliveryBlockerView {
		const idle = isIdle(blocker, controller);
		const inspect = resourceFor(blocker.inspect, controller);
		const notes = [
			...(trace.controllers.length > 1 ? [`${PROVIDERS[controller.provider]} ${objectLabel(controller.object)}.`] : []),
			...(idle ? ["No change is known to wait for this."] : []),
		];
		return {
			title: blockerTitle(blocker, idle),
			neutral: blocker.intentional || idle,
			message: blocker.message,
			elsewhere: elsewhere(blocker),
			note: notes.join(" ") || undefined,
			inspectLabel: sameObject(blocker.inspect, trace.target) ? undefined : `Inspect ${objectLabel(blocker.inspect)}`,
			inspect,
			nextEligibleAt: blocker.nextEligibleAt && time(blocker.nextEligibleAt),
			evidence: blocker.evidence.map(line),
		};
	}

	const sections: DeliverySection[] = [
		...trace.workloads.map((workload) => ({ ...workloadSection(workload), ...openFor(workload.object) })),
		...trace.controllers.flatMap((controller) => [controllerSection(controller), ...lineageSection(controller, { line, openFor })]),
	];
	if (trace.claims.length > 0) {
		// A conflict explains the state, so it comes before what each controller reports.
		sections.splice(trace.claimsConflict ? 0 : sections.length, 0, {
			title: trace.claimsConflict ? "Competing claims" : "Ownership claim",
			note: trace.claimsConflict ? "More than one controller claims this object. Each can overwrite the other." : undefined,
			facts: trace.claims.map((claim) => {
				const claimant = trace.claimsConflict && trace.controllers.find(({ object }) =>
					object.kind === claim.kind && object.name === claim.name && object.namespace === claim.namespace);
				return { ...claimFact(PROVIDERS[claim.provider], claim), ...(claimant && openFor(claimant.object)) };
			}),
		});
	}
	if (trace.ownerChain.length > 0) {
		sections.push({
			title: "Owned by",
			facts: trace.ownerChain.map((owner) => ({
				label: owner.kind,
				value: `${owner.namespace ? `${owner.namespace}/` : ""}${owner.name}`,
				evidence: [`${BASES.liveObservation} · metadata.ownerReferences${owner.uid ? ` · UID ${owner.uid}` : ""}`],
				...openFor(owner),
			})),
		});
	}
	return {
		blockers: trace.controllers.flatMap((controller) => controller.blockers.map((blocker) => blockerView(controller, blocker))),
		sections,
		gaps: [...trace.gaps, ...trace.controllers.flatMap((controller) => controller.gaps)].map(gapView),
	};
}

/** A controller that finished says so in its own words while the trace as a whole did not deliver. */
function controllerBadge(state: DeliveryState, traced: DeliveryState): DeliveryBadge {
	return state === "delivered" && traced !== "delivered" ? { label: "Reports delivered", tone: "neutral" } : deliveryState(state);
}

function gapView({ reason, message, object }: DeliveryGap): DeliveryGapView {
	return { reason: GAPS[reason], message, object: object && objectLabel(object) };
}

/**
 * Images live Pods report, one row per container, image, digest and state. After an in-place edit
 * the Pod spec names an image that does not run yet, so it only stands in for a missing report.
 */
function workloadSection(workload: DeliveryWorkload): DeliverySection {
	type Running = DeliveryContainer & { pods: string[] };
	const running = new Map<string, Running>();
	for (const pod of workload.pods) {
		for (const container of pod.containers) {
			const { name, init, image, imageId, ready, reason } = container;
			// The kubelet can report a bare image ID, which names no image.
			const reportedImage = container.reportedImage?.startsWith("sha256:") ? undefined : container.reportedImage;
			const key = JSON.stringify([pod.revision === "previous", name, init, reportedImage ?? image, !reportedImage, imageId, ready, reason]);
			const group = running.get(key) ?? { ...container, reportedImage, pods: [] };
			group.pods.push(`${objectLabel(pod.object)}${pod.revision === "previous" ? " (old revision)" : ""}`);
			running.set(key, group);
		}
	}
	const facts: DeliveryFact[] = Array.from(running.values(), ({ name, init, image, reportedImage, imageId, ready, reason, pods }) => {
		const count = `${pods.length} ${pods.length === 1 ? "Pod" : "Pods"}`;
		const state = `${init ? "Init container" : "Container"} ${ready ? "ready" : "not ready"} in ${count}${reason ? `, ${reason}` : ""}.`;
		const named = pods.slice(0, EVIDENCE_POD_LIMIT).join(", ");
		const digest = imageId?.slice(imageId.lastIndexOf("@") + 1);
		const more = pods.length > EVIDENCE_POD_LIMIT ? ` and ${pods.length - EVIDENCE_POD_LIMIT} more` : "";
		const status = `${BASES.liveObservation} · ${named}${more} · status.${init ? "initContainerStatuses" : "containerStatuses"}[${name}]`;
		return {
			label: name,
			value: reportedImage ?? image,
			note: `${state} ${reportedImage ? "" : "Image name declared, not reported. "}${digest ? `Digest ${shortHashes(digest)}` : "Digest not reported."}`,
			copyNote: digest ? copyOf("digest", digest) : undefined,
			evidence: reportedImage ? [status] : [`${BASES.declared} · ${named}${more} · spec.${init ? "initContainers" : "containers"}[${name}]`, status],
		};
	});
	const object = objectLabel(workload.object);
	if (workload.object.kind !== "Pod") {
		facts.push(
			{ label: "Rollout", value: ROLLOUTS[workload.rollout], evidence: [`${BASES.liveObservation} · ${object} · status`] },
			{
				label: "Pod template",
				value: workload.templateImages.join(", ") || "No images reported",
				note: "What Kubernetes was last told to run.",
				evidence: [`${BASES.declared} · ${object} · spec.template.spec.containers`],
			},
		);
	}
	return { title: `Running on ${object}`, note: podsNote(workload), facts };
}

function podsNote({ pods, podsTruncated }: DeliveryWorkload): string | undefined {
	if (podsTruncated) return pods.length > 0
		? "The Pod list is incomplete, so other images may be running."
		: "The Pods could not be read, so the running images are unverified.";
	return pods.length === 0 ? "No Pods were found." : undefined;
}
