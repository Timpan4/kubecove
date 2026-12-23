import type { ChipVariant } from "./constants";
import type { FluxAutomationTarget, FluxAutomationTrace, FluxImageStepKind, FluxImageStepState, FluxTraceObject, FluxTraceRole } from "@/lib/flux-automation-types";
import type { DeliveryObjectRef, DeliveryStatusFact } from "@/lib/delivery-types";
import type { ResourceSummary } from "@/lib/types";

const KINDS = new Map<string, readonly string[]>([
	["image.toolkit.fluxcd.io", ["ImageRepository", "ImagePolicy", "ImageUpdateAutomation"]],
	["notification.toolkit.fluxcd.io", ["Receiver", "Alert", "Provider"]],
]);

/** What to trace for a Flux image or notification object, or null for every other resource. */
export function fluxAutomationTarget(resource: ResourceSummary, uid: string | undefined): FluxAutomationTarget | null {
	const { apiVersion, kind, name, namespace } = resource;
	const group = apiVersion?.split("/")[0] ?? "";
	if (!apiVersion || !namespace || !KINDS.get(group)?.includes(kind)) return null;
	const target: FluxAutomationTarget = { apiVersion, kind, name, namespace };
	if (uid) target.uid = uid;
	return target;
}

export function fluxAutomationTitle(target: FluxAutomationTarget): string {
	return target.apiVersion.startsWith("image.") ? "Image update path" : "Notification path";
}

export const ROLE_LABELS = {
	repository: "Image repository",
	policy: "Image policy",
	automation: "Update automation",
	source: "Source",
	receiver: "Receiver",
	requested: "Requested resource",
	alert: "Alert",
	eventSource: "Event source",
	provider: "Provider",
} satisfies Record<FluxTraceRole, string>;

export const STEP_LABELS = {
	selection: "Selection",
	commit: "Commit",
	fetch: "Fetch",
	deployment: "Deployment",
} satisfies Record<FluxImageStepKind, string>;

export const STEP_STATES = {
	done: { label: "Done", tone: "success" },
	notDone: { label: "Not yet", tone: "warning" },
	unknown: { label: "Unknown", tone: "neutral" },
} satisfies Record<FluxImageStepState, { label: string; tone: ChipVariant }>;

/** Why the trace shows no path, for a kind or version it does not follow. */
export function unsupportedText(trace: FluxAutomationTrace): string | null {
	if (trace.support === "notInstalled") return `${trace.object.kind} is not installed in this cluster.`;
	if (trace.support === "unknownVersion") {
		return `KubeCove does not interpret ${trace.object.kind} at ${trace.object.apiVersion}. The rest of this tab shows the resource as reported.`;
	}
	return null;
}

export function objectName(object: DeliveryObjectRef): string {
	return object.namespace ? `${object.namespace}/${object.name}` : object.name;
}

export function objectTitle({ role, object }: FluxTraceObject): string {
	return `${ROLE_LABELS[role]} · ${object.kind} ${objectName(object)}`;
}

/** A Ready condition that is False, or a Stalled one that is True. */
export function factFails(fact: DeliveryStatusFact): boolean {
	return (fact.label === "Ready" && fact.value === "False") || (fact.label === "Stalled" && fact.value === "True");
}
