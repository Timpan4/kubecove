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
	DeliveryTraceTarget,
	DeliveryWorkload,
} from "@/lib/delivery-types";
import type { ResourceSummary } from "@/lib/types";
import type { TimestampTimezone } from "@/lib/settings";
import { formatExactTimestamp } from "@/components/timestamp-format";
import type { ChipVariant } from "./constants";

// The text of the Delivery section. `rust/gpui/src/inspector/delivery_trace/model.rs` says the same.

const WORKLOAD_VERSIONS = new Map([
	["Pod", "v1"],
	["ReplicaSet", "apps/v1"],
	["Deployment", "apps/v1"],
	["StatefulSet", "apps/v1"],
	["DaemonSet", "apps/v1"],
]);
const CONTROLLERS = new Set([
	"argoproj.io/Application",
	"kustomize.toolkit.fluxcd.io/Kustomization",
	"helm.toolkit.fluxcd.io/HelmRelease",
]);
/** GitOps kinds a trace can point to, by API group and kind, with their plural. All are namespaced. */
const GITOPS_PLURALS = new Map([
	["argoproj.io/Application", "applications"],
	["argoproj.io/ApplicationSet", "applicationsets"],
	["argoproj.io/AppProject", "appprojects"],
	["kustomize.toolkit.fluxcd.io/Kustomization", "kustomizations"],
	["helm.toolkit.fluxcd.io/HelmRelease", "helmreleases"],
	["source.toolkit.fluxcd.io/GitRepository", "gitrepositories"],
	["source.toolkit.fluxcd.io/OCIRepository", "ocirepositories"],
	["source.toolkit.fluxcd.io/HelmRepository", "helmrepositories"],
	["source.toolkit.fluxcd.io/HelmChart", "helmcharts"],
	["source.toolkit.fluxcd.io/Bucket", "buckets"],
	["source.toolkit.fluxcd.io/ExternalArtifact", "externalartifacts"],
]);
const MANAGED_WORKLOAD_LIMIT = 10;
const EVIDENCE_POD_LIMIT = 3;

function groupKind(apiVersion: string, kind: string): string {
	return `${apiVersion.split("/", 1)[0]}/${kind}`;
}

/** What to trace for an open resource, or null when it has no Delivery section. */
export function deliveryTarget(resource: ResourceSummary, uid: string | undefined): DeliveryTraceTarget | null {
	const { apiVersion, kind, name, namespace } = resource;
	if (!namespace) return null;
	const target = { kind, namespace, name, ...(uid && { uid }) };
	if (!resource.dynamic) {
		const version = WORKLOAD_VERSIONS.get(kind);
		if (!version || (apiVersion && apiVersion !== version)) return null;
		return { role: "workload", apiVersion: version, ...target };
	}
	return apiVersion && CONTROLLERS.has(groupKind(apiVersion, kind)) ? { role: "controller", apiVersion, ...target } : null;
}

/** The detail to open for a reference, or null when KubeCove has no page for its kind. */
export function deliveryObjectResource(ref: DeliveryObjectRef): ResourceSummary | null {
	if (!ref.namespace) return null;
	const identity = {
		cluster: ref.cluster,
		kind: ref.kind,
		name: ref.name,
		namespace: ref.namespace,
		...(ref.uid && { uid: ref.uid }),
		age: "",
		health: "unknown",
	} satisfies Partial<ResourceSummary>;
	const workloadVersion = WORKLOAD_VERSIONS.get(ref.kind);
	if (workloadVersion && (!ref.apiVersion || ref.apiVersion === workloadVersion)) {
		return { ...identity, apiVersion: workloadVersion };
	}
	const [group, version] = (ref.apiVersion ?? "").split("/");
	const plural = GITOPS_PLURALS.get(`${group}/${ref.kind}`);
	if (!plural || !version) return null;
	return { ...identity, apiVersion: `${group}/${version}`, group, version, plural, namespaced: true, dynamic: true };
}

/** Whether two references name one object. A UID is compared only when both have one. */
function sameObject(a: DeliveryObjectRef, b: DeliveryObjectRef): boolean {
	return a.cluster === b.cluster && a.kind === b.kind && a.namespace === b.namespace && a.name === b.name
		&& groupKind(a.apiVersion ?? b.apiVersion ?? "", a.kind) === groupKind(b.apiVersion ?? a.apiVersion ?? "", b.kind);
}

export function objectLabel(ref: Pick<DeliveryObjectRef, "kind" | "namespace" | "name">): string {
	return `${ref.kind} ${ref.namespace ? `${ref.namespace}/` : ""}${ref.name}`;
}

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

function blockerTitle({ kind, intentional }: DeliveryBlocker): string {
	const label = BLOCKERS[kind];
	if (intentional) return `Held on purpose · ${label.toLowerCase()}`;
	return `${label.charAt(0).toUpperCase()}${label.slice(1)}`;
}

export interface DeliveryBlockerView {
	title: string;
	intentional: boolean;
	message: string;
	inspectLabel: string;
	/** Null when the object is already open, has no page, or lives in an unverified cluster. */
	inspect: ResourceSummary | null;
	nextEligibleAt?: string;
	evidence: string[];
}

export interface DeliveryFact {
	label: string;
	value: string;
	note?: string;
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
export function deliveryView(trace: DeliveryTrace, timezone: TimestampTimezone): DeliveryView {
	const time = (value: string) => zonedTimestamp(value, timezone);
	// An unverified destination's workloads live in a cluster KubeCove cannot name, so a same-named
	// object in this context would be the wrong one.
	const resourceFor = (ref: DeliveryObjectRef, controller?: DeliveryController) =>
		sameObject(ref, trace.target) || (controller?.destination.state === "unverified" && WORKLOAD_VERSIONS.has(ref.kind))
			? null
			: deliveryObjectResource(ref);
	const openFor = (ref: DeliveryObjectRef, controller?: DeliveryController): Pick<DeliveryFact, "open"> => {
		const resource = resourceFor(ref, controller);
		return resource ? { open: { label: `Open ${objectLabel(ref)}`, resource } } : {};
	};
	const claimFact = (label: string, claim: DeliveryClaim): DeliveryFact => ({
		label,
		value: objectLabel(claim),
		note: CONFIRMATIONS[claim.confirmation],
		evidence: [evidenceLine(claim.evidence, time)],
	});

	function controllerSection(controller: DeliveryController): DeliverySection {
		const { destination, sources, managedWorkloads } = controller;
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
					value: revision.value,
					evidence: [evidenceLine(revision.evidence, time)],
				})),
				{
					label: "Destination",
					value: `${destination.label}${destination.namespace ? `, namespace ${destination.namespace}` : ""}`,
					note: destination.state === "unverified"
						? "Unverified. No context is known to be this cluster, so its live objects are not read or opened."
						: "The cluster this controller runs in.",
					evidence: [evidenceLine(destination.evidence, time)],
				},
				...sources.map((source, index) => ({
					label: several ? `Source ${index + 1}` : "Source",
					value: `${source.label}${source.path ? `, path ${source.path}` : ""}`,
					evidence: [`${BASES.declared} · ${objectLabel(source.object ?? controller.object)}`],
					...(source.object && openFor(source.object)),
				})),
				...controller.statuses.map((status) => ({
					label: status.label,
					value: status.value,
					note: status.message,
					evidence: [evidenceLine(status.evidence, time)],
				})),
				...controller.managedBy.map((claim) => claimFact("Managed by", claim)),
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

	const sections = [
		...trace.workloads.map((workload) => ({ ...workloadSection(workload), ...openFor(workload.object) })),
		...trace.controllers.map(controllerSection),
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
		blockers: trace.controllers.flatMap((controller) => controller.blockers.map((blocker) => ({
			title: blockerTitle(blocker),
			intentional: blocker.intentional,
			message: blocker.message,
			inspectLabel: `Inspect ${objectLabel(blocker.inspect)}`,
			inspect: resourceFor(blocker.inspect, controller),
			nextEligibleAt: blocker.nextEligibleAt && time(blocker.nextEligibleAt),
			evidence: blocker.evidence.map((evidence) => evidenceLine(evidence, time)),
		}))),
		sections,
		gaps: [...trace.gaps, ...trace.controllers.flatMap((controller) => controller.gaps)].map(gapView),
	};
}

function gapView({ reason, message, object }: DeliveryGap): DeliveryGapView {
	return { reason: GAPS[reason], message, object: object && objectLabel(object) };
}

/** A controller that finished says so in its own words while the trace as a whole did not deliver. */
function controllerBadge(state: DeliveryState, traced: DeliveryState): DeliveryBadge {
	return state === "delivered" && traced !== "delivered" ? { label: "Reports delivered", tone: "neutral" } : deliveryState(state);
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
		const more = pods.length > EVIDENCE_POD_LIMIT ? ` and ${pods.length - EVIDENCE_POD_LIMIT} more` : "";
		const status = `${BASES.liveObservation} · ${named}${more} · status.${init ? "initContainerStatuses" : "containerStatuses"}[${name}]`;
		return {
			label: name,
			value: reportedImage ?? image,
			note: `${state} ${reportedImage ? "" : "Image name declared, not reported. "}${imageId ? `Digest ${imageId.slice(imageId.lastIndexOf("@") + 1)}` : "Digest not reported."}`,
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
