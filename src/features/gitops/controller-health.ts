import type { StatusTone } from "@/components/status-badge-styles";
import type {
	GitOpsController,
	GitOpsControllerInstance,
	GitOpsControllerState,
	GitOpsProviderHealth,
	GitOpsReadGap,
} from "@/lib/gitops-controllers";
import type { ResourceSummary } from "@/lib/types";

// `rust/gpui/src/gitops_surface/controllers.rs` renders the same text.

const STATE_LABELS = {
	ready: "Ready",
	degraded: "Degraded",
	scaledToZero: "Scaled to zero",
	unknown: "Unknown",
} satisfies Record<GitOpsControllerState, string>;

export const CONTROLLER_TONES = {
	ready: "success",
	degraded: "error",
	scaledToZero: "neutral",
	unknown: "warning",
} satisfies Record<GitOpsControllerState, StatusTone>;

export const PROVIDER_TONES = {
	ready: "success",
	degraded: "error",
	incomplete: "warning",
	notFound: "warning",
	unreadable: "warning",
	notInstalled: "neutral",
} satisfies Record<GitOpsProviderHealth["state"], StatusTone>;

export function providerName(health: GitOpsProviderHealth): string {
	return health.provider === "argo" ? "Argo CD" : "Flux";
}

export function providerStatus(health: GitOpsProviderHealth): string {
	if (health.state === "notFound") return "Not found";
	if (health.state === "unreadable") return "Not readable";
	if (health.state === "notInstalled") return "Not installed";
	const controllers = health.instances.flatMap((instance) => instance.controllers);
	const ready = controllers.filter((controller) => controller.state === "ready").length;
	return `${ready} of ${controllers.length} ready`;
}

export function controllerState(controller: GitOpsController): string {
	return STATE_LABELS[controller.state];
}

export function controllerReplicas(controller: GitOpsController): string {
	return `${controller.readyReplicas}/${controller.desiredReplicas} ready`;
}

export function controllerVersion(controller: GitOpsController): string {
	if (controller.versionSource === "digestOnly") return "Version unknown (digest-only image)";
	if (!controller.version) return "Version unknown";
	return `${controller.version} (${controller.versionSource === "imageTag" ? "image tag" : "version label"})`;
}

/** The first failing container, or the restart count. */
export function controllerRestarts(controller: GitOpsController): string {
	const { restarts } = controller;
	const count = restarts === null
		? "Restarts not readable"
		: `${restarts}${controller.podsPartial ? "+" : ""} restart${restarts === 1 ? "" : "s"}`;
	const [first, ...others] = controller.failing;
	if (!first) return count;
	const more = others.length > 0 ? `, ${others.length} more failing` : "";
	return `${first.container}: ${first.reason}${more}, ${count}`;
}

export function controllerTransition(controller: GitOpsController, time: string | null): string {
	if (!time) return "Last transition unknown";
	return `${controller.lastTransitionSource === "podReady" ? "Pod readiness" : "Availability"} changed ${time}`;
}

/** `transition` is the row's `controllerTransition` text. */
export function controllerLabel(controller: GitOpsController, transition: string): string {
	return [
		`Open ${controller.kind} ${controller.name} in ${controller.namespace}`,
		controllerState(controller),
		controllerReplicas(controller),
		controllerVersion(controller),
		controllerRestarts(controller),
		transition,
		controller.component,
	].join(" · ");
}

/** The provider's explanation, or null when the ready count already says it all. */
export function providerDetail(health: GitOpsProviderHealth): string | null {
	return health.state === "ready" && health.readGaps.length === 0 ? null : health.detail;
}

export function instanceTitle(instance: GitOpsControllerInstance): string {
	const name = instance.instance === instance.namespace ? null : instance.instance;
	return [instance.namespace, name, instance.core ? "Argo CD Core" : null].filter(Boolean).join(" · ");
}

export function instanceNotes(instance: GitOpsControllerInstance): string[] {
	const names = (expected: boolean) => instance.absent.filter((item) => item.expected === expected).map((item) => item.component).join(", ");
	return [
		...note("Expected but not found", names(true)),
		...note("Not found, optional", names(false)),
	];
}

function gapNotes(gaps: GitOpsReadGap[]): string[] {
	return gaps.map((gap) => `${gap.outcome === "denied" ? "Denied" : "Failed"}: ${gap.permission} in ${gap.namespace ?? "all namespaces"}`);
}

export function providerNotes(health: GitOpsProviderHealth): string[] {
	return [
		...note("Served APIs", health.servedApis.map((api) => `${api.kind} ${api.versions.join("/")}`).join(", ")),
		...note("CRDs not served", health.missingKinds.join(", ")),
		...note("API discovery did not answer for", health.unknownKinds.join(", ")),
		...gapNotes(health.readGaps),
	];
}

function note(label: string, value: string): string[] {
	return value ? [`${label}: ${value}`] : [];
}

export function gapSummary(health: GitOpsProviderHealth): string | null {
	const count = health.readGaps.length;
	return count > 0 ? `${count} read${count === 1 ? "" : "s"} denied or failed` : null;
}

const RESOURCE_HEALTH = { ready: "healthy", degraded: "degraded", scaledToZero: "unknown", unknown: "unknown" } as const;

/** The workload the existing resource details open. */
export function controllerResource(controller: GitOpsController, cluster: string): ResourceSummary {
	const { kind, name, namespace, readyReplicas, desiredReplicas } = controller;
	return {
		kind,
		cluster,
		name,
		namespace,
		age: "-",
		apiVersion: "apps/v1",
		group: "apps",
		version: "v1",
		plural: kind === "Deployment" ? "deployments" : "statefulsets",
		namespaced: true,
		health: RESOURCE_HEALTH[controller.state],
		ready: `${readyReplicas}/${desiredReplicas}`,
		uid: controller.uid ?? undefined,
	};
}
