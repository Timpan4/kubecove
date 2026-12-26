import type { StatusTone } from "@/components/status-badge-styles";
import type { DeliveryObjectRef, DeliveryProvider } from "@/lib/delivery-types";
import type {
	DefinitionBasis, DefinitionDifference, DefinitionEffect, DefinitionPreview, DefinitionRetirementMode, DefinitionRetirementOutcome, DefinitionTarget,
} from "@/lib/gitops-definitions-types";
import type { PlanObjectRef, PlanSelectedObject } from "@/lib/plans-types";
import type { ResourceSummary } from "@/lib/types";

// The words of the definition preview. `rust/gpui/src/gitops_definitions` says the same.

const KINDS = new Map<string, readonly string[]>([
	["argoproj.io", ["Application", "ApplicationSet", "AppProject"]],
	["source.toolkit.fluxcd.io", ["GitRepository", "OCIRepository", "HelmRepository", "HelmChart", "Bucket"]],
	["kustomize.toolkit.fluxcd.io", ["Kustomization"]],
	["helm.toolkit.fluxcd.io", ["HelmRelease"]],
	["image.toolkit.fluxcd.io", ["ImageRepository", "ImagePolicy", "ImageUpdateAutomation"]],
	["notification.toolkit.fluxcd.io", ["Alert", "Provider", "Receiver"]],
]);

/** Whether a listed object is a definition that KubeCove can draft. */
export function isDefinition({ apiVersion, kind }: Pick<ResourceSummary, "apiVersion" | "kind">): boolean {
	return KINDS.get(apiVersion?.split("/", 1)[0] ?? "")?.includes(kind) === true;
}

/** What to read for an open object, or null until its UID is known. */
export function definitionTarget({ apiVersion, kind, namespace, name }: ResourceSummary, uid: string | undefined): PlanSelectedObject | null {
	return apiVersion && namespace && uid ? { apiVersion, kind, namespace, name, uid } : null;
}

export const PROVIDER_LABELS = { argo: "Argo CD", flux: "Flux" } as const satisfies Record<DeliveryProvider, string>;

export const objectTitle = ({ kind, namespace, name }: Pick<DeliveryObjectRef, "kind" | "namespace" | "name">) => `${kind} ${namespace ? `${namespace}/` : ""}${name}`;

const sameObject = (a: PlanObjectRef, b: PlanObjectRef) =>
	a.apiVersion === b.apiVersion && a.kind === b.kind && a.namespace === b.namespace && a.name === b.name;

interface Label {
	label: string;
	tone: StatusTone;
}

export const EFFECTS = {
	added: { label: "Added", tone: "success" },
	changed: { label: "Changed", tone: "info" },
	removed: { label: "Removed", tone: "error" },
	preserved: { label: "Preserved", tone: "neutral" },
	unchanged: { label: "Unchanged", tone: "neutral" },
	unknown: { label: "Unknown", tone: "warning" },
} as const satisfies Record<DefinitionEffect, Label>;

/** Everything after the object name on its line. */
export function targetDetail({ destination, newDestination, rolloutGroup, reason }: DefinitionTarget): string {
	const place = destination ? `, ${destination}${newDestination ? ` → ${newDestination}` : ""}` : newDestination ? `, → ${newDestination}` : "";
	return `${place}${rolloutGroup ? ` · ${rolloutGroup}` : ""}${reason ? ` · ${reason}` : ""}`;
}

export const BASES = {
	controllerReported: { label: "Controller report", meaning: "What the controller last reported. It can be older than the cluster." },
	localRender: { label: "Local render", meaning: "Rendered by KubeCove. The controller renders it again." },
	serverDryRun: { label: "Server dry run", meaning: "What the API server would store. Nothing was stored." },
	observedLive: { label: "Live object", meaning: "Read from the cluster for this preview." },
} as const satisfies Record<DefinitionBasis, { label: string; meaning: string }>;

export const RETIREMENT_MODES = {
	cascade: "Remove what it delivered",
	orphan: "Keep what it delivered",
} as const satisfies Record<DefinitionRetirementMode, string>;

/** Why the generated objects are missing, when only an Argo CD server can name them. An empty list never says so by itself. */
export function missingGeneration({ generation }: Pick<DefinitionPreview, "generation">): string | null {
	return generation?.evaluator === "needsServer" ? generation.message : null;
}

/** Something was left out, so nothing in the preview counts as the whole effect. */
export function isPartial({ generation, partial, targetsComplete, retirement }: DefinitionPreview): boolean {
	return partial.length > 0 || !targetsComplete || missingGeneration({ generation }) !== null || retirement?.outcomes.some(({ complete }) => !complete) === true;
}

export function outcomeLines({ effect, blockedReason, removed, retained }: DefinitionRetirementOutcome): string[] {
	return [
		effect,
		...(blockedReason ? [blockedReason] : []),
		...removed.map((object) => `Removed: ${objectTitle(object)}`),
		...retained.map((object) => `Kept: ${objectTitle(object)}`),
	];
}

export type ShownDifference =
	| { kind: "withheld"; reason: string }
	/** `incomplete` names inputs of this object that were not compared. The patch then is not the exact one. */
	| { kind: "patch"; before: string; after: string; incomplete: boolean };

/** A withheld reason always wins, so that no part of an incomplete render can pass for a patch. */
export function shownDifference({ object, beforeYaml, afterYaml, withheldReason }: DefinitionDifference, { partial }: Pick<DefinitionPreview, "partial">): ShownDifference {
	if (withheldReason) return { kind: "withheld", reason: withheldReason };
	if (beforeYaml === undefined && afterYaml === undefined) return { kind: "withheld", reason: "No content was reported for this object." };
	return { kind: "patch", before: beforeYaml ?? "", after: afterYaml ?? "", incomplete: partial.some((item) => item.object && sameObject(item.object, object)) };
}

/** The direct change can be reviewed. The backend decides again when it reviews. */
export function canReview({ directBlockedReason, issues }: DefinitionPreview): boolean {
	return !directBlockedReason && !issues.some(({ severity }) => severity === "error");
}
