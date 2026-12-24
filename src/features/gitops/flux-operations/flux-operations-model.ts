import type { DeliveryObjectRef, DeliveryRevisionRole } from "@/lib/delivery-types";
import type { FluxOperationAvailability, FluxOperationKind, FluxOperationPreview, FluxOperationState, FluxOperationTarget, FluxRemediation } from "@/lib/flux-operations-types";
import type { ResourceSummary } from "@/lib/types";

// The text of the Flux operations section and its review. The scenarios in
// `e2e/parity/scenarios/flux-operations.json` hold GPUI to the same words.

const FLUX_GROUP = ".toolkit.fluxcd.io";
const APPLIERS = new Set(["Kustomization", "HelmRelease"]);

/** Whether the object is one of Flux's own kinds. Rust decides which of them have operations. */
export function isFluxObject({ dynamic, apiVersion }: ResourceSummary): boolean {
	return dynamic === true && (apiVersion?.split("/", 1)[0] ?? "").endsWith(FLUX_GROUP);
}

/** The exact object on screen, or null until its UID is known. */
export function fluxOperationTarget(resource: ResourceSummary, uid: string | undefined): FluxOperationTarget | null {
	const { cluster, apiVersion, kind, namespace, name } = resource;
	if (!isFluxObject(resource) || !apiVersion || !namespace || !uid) return null;
	return { clusterContext: cluster, apiVersion, kind, namespace, name, uid };
}

export interface FluxOperationText {
	label: string;
	/** Names the operation in "Review {noun} for ...". */
	noun: string;
	/** `source` is true for an object that Flux fetches and does not apply. */
	description: (source: boolean) => string;
}

const TEXT = {
	reconcile: {
		label: "Reconcile now",
		noun: "reconcile",
		description: (source) => source ? "Ask Flux to fetch this source now." : "Ask Flux to apply the artifact its source already has. The source is not fetched.",
	},
	suspend: {
		label: "Suspend",
		noun: "suspend",
		description: (source) => source ? "Stop Flux from fetching this source until it is resumed." : "Stop Flux from reconciling this object until it is resumed.",
	},
	resume: { label: "Resume", noun: "resume", description: () => "Let Flux work on this object again, starting now." },
} satisfies Record<FluxOperationKind, FluxOperationText>;

export function operationText(operation: FluxOperationKind): FluxOperationText {
	return TEXT[operation];
}

/** Replaces the message of a lost answer once a report shows the request. */
export const FOUND = "A later read shows this request on the object. This does not show that Flux acted on it.";

export const isSourceKind = (kind: string) => !APPLIERS.has(kind);

/** The operations to show, with Suspend or Resume, whichever fits. */
export function shownOperations({ operations, suspended }: FluxOperationState): FluxOperationAvailability[] {
	return operations.filter(({ operation }) => operation !== (suspended ? "suspend" : "resume"));
}

/** Why an operation is blocked. The object's own state comes before the permission. */
export function blockedReason({ available, blockedReason: reason, permission }: FluxOperationAvailability): string | null {
	return available ? null : reason ?? permission.reason;
}

export function objectTitle({ kind, namespace, name }: Pick<DeliveryObjectRef, "kind" | "namespace" | "name">): string {
	return `${kind} ${namespace ? `${namespace}/` : ""}${name}`;
}

export const reviewTitle = (operation: FluxOperationKind, target: FluxOperationTarget) =>
	`Review ${operationText(operation).noun} for ${objectTitle(target)}`;

export interface ReviewLine {
	label?: string;
	value: string;
}

export interface ReviewSection {
	title: string;
	lines: ReviewLine[];
	/** Facts to weigh before the submit, not just context. */
	caution?: boolean;
}

const PROVIDERS = { argo: "Argo CD", flux: "Flux" };
const ROLES = { configured: "Configured", available: "Available", attempted: "Attempted", applied: "Applied" } satisfies Record<DeliveryRevisionRole, string>;
const DRIFT = new Map([["enabled", "Enabled, corrects drift"], ["warn", "Warn only"], ["disabled", "Disabled"]]);

const count = (amount: number, noun: string) => `${amount} ${noun}${amount === 1 ? "" : "s"}`;

export function remediationText({ strategy, retries, remediation, remediateLastFailure }: FluxRemediation): string {
	if (strategy === "RetryOnFailure") return "Retries without remediation.";
	if (retries === 0) return remediateLastFailure ? `No retries, ${remediation} after a failure.` : "No retries. The failure is left as it is.";
	if (retries < 0) return `Unlimited retries, ${remediation} before each.`;
	const amount = retries === 1 ? "1 retry" : `${retries} retries`;
	return `${amount}, ${remediation} before each${remediateLastFailure ? " and after the last failure." : ". The last failure is left as it is."}`;
}

const text = (value: string): ReviewLine => ({ value });

/** What the review shows below the effect, most important first. A section without lines is left out. */
export function reviewSections(preview: FluxOperationPreview, permission: FluxOperationAvailability["permission"] | undefined): ReviewSection[] {
	const { release, consumers, queuedChange } = preview;
	const hidden = consumers ? consumers.total - consumers.objects.length : 0;
	const sections: ReviewSection[] = [
		{ title: "Read before you continue", caution: true, lines: preview.warnings.map(text) },
		{ title: "Field changes", lines: preview.changes.map(({ field, before, after }) => ({ label: field, value: `${before ?? "Not set"} → ${after ?? "Not set"}` })) },
		{ title: "Blocked now", caution: true, lines: preview.blockers.map(({ message }) => text(message)) },
		{ title: "Queued change", caution: queuedChange?.state === "waiting", lines: queuedChange ? [text(queuedChange.message)] : [] },
		{
			title: "Source",
			lines: [
				...preview.sources.map(({ label, path }) => text(path ? `${label}, path ${path}` : label)),
				...preview.revisions.map(({ role, value }) => ({ label: ROLES[role], value })),
			],
		},
		{ title: "Managed by", lines: preview.owners.map((owner) => text(`${PROVIDERS[owner.provider]} ${objectTitle(owner)}`)) },
		{ title: "Depends on", lines: preview.dependencies.map((object) => text(objectTitle(object))) },
		{
			title: "Used by",
			lines: consumers ? [
				...consumers.objects.map((object) => text(objectTitle(object))),
				...(hidden > 0 ? [text(`${hidden} more are not shown.`)] : []),
				...(consumers.complete ? [] : [text("This list may be incomplete.")]),
			] : [],
		},
		{
			title: "Remediation and drift",
			lines: release ? [
				{ label: "Install", value: remediationText(release.install) },
				{ label: "Upgrade", value: remediationText(release.upgrade) },
				{ label: "Drift detection", value: DRIFT.get(release.driftDetection) ?? release.driftDetection },
				{ label: "Reported failures", value: `${count(release.installFailures, "install")}, ${count(release.upgradeFailures, "upgrade")}` },
			] : [],
		},
		{ title: "Permission", lines: permission ? [{ label: permission.requiredPermission, value: permission.reason }] : [] },
		{ title: "Not verified", lines: preview.gaps.map(({ message }) => text(message)) },
	];
	return sections.filter(({ lines }) => lines.length > 0);
}
