import type {
	DebugContainerObservation,
	DebugContainerPreview,
	DebugContainerRequest,
	DebugContainerState,
	DebugContainerStatus,
	DebugPodTarget,
	DebugProfile,
	DebugShell,
} from "@/lib/debug-containers-types";
import type { ResourceSummary } from "@/lib/types";

// The text of the Debug containers section and its review (ADR 0048). The scenarios in
// `e2e/parity/scenarios/debug-containers.json` hold GPUI to the same words.

export const REPLACED = "The Pod was replaced. Open the new Pod to add a debug container.";
const GONE = "This Pod no longer exists.";
const POLL_MS = 2_000;
const SLOW_POLL_MS = 10_000;

export const PROFILES = [
	{ value: "general", label: "General", description: "Adds SYS_PTRACE, so tools can trace the target container's processes." },
	{ value: "baseline", label: "Baseline", description: "Sets no security context of its own." },
	{ value: "restricted", label: "Restricted", description: "Meets the restricted Pod Security Standard and does not run as root." },
] satisfies { value: DebugProfile; label: string; description: string }[];
export const SHELLS: readonly DebugShell[] = ["sh", "bash"];
export const shellPath = (shell: DebugShell) => `/bin/${shell}`;

/** The exact Pod on screen, or null until its UID is known. */
export function debugPodTarget({ cluster, namespace, name, uid }: ResourceSummary): DebugPodTarget | null {
	return namespace && uid ? { clusterContext: cluster, namespace, podName: name, podUid: uid } : null;
}

export const podTitle = ({ namespace, podName }: DebugPodTarget) => `Pod ${namespace}/${podName}`;
export const reviewTitle = (target: DebugPodTarget) => `Review debug container for ${podTitle(target)}`;

/** The choices in the form. */
export interface DebugDraft {
	/** A vetted reference, or empty for a typed one. */
	image: string;
	customImage: string;
	/** Empty for none. */
	targetContainer: string;
	shell: DebugShell;
	profile: DebugProfile;
}

export function initialDraft({ images, defaultTargetContainer }: DebugContainerState): DebugDraft {
	return {
		image: images[0]?.reference ?? "",
		customImage: "",
		targetContainer: defaultTargetContainer ?? "",
		shell: images[0]?.shells[0] ?? "sh",
		profile: "general",
	};
}

/** The shells of a vetted image. A typed image can have either. */
export function shellsOf({ images }: DebugContainerState, image: string): readonly DebugShell[] {
	return images.find(({ reference }) => reference === image)?.shells ?? SHELLS;
}

export function withImage(draft: DebugDraft, state: DebugContainerState, image: string): DebugDraft {
	const shells = shellsOf(state, image);
	return { ...draft, image, shell: shells.includes(draft.shell) ? draft.shell : (shells[0] ?? "sh") };
}

/** Null while the image is missing. */
export function debugRequest(target: DebugPodTarget, draft: DebugDraft, kubeconfigEnvVar?: string): DebugContainerRequest | null {
	const image = draft.image || draft.customImage.trim();
	if (!image) return null;
	const { targetContainer, shell, profile } = draft;
	return { target, image, shell, profile, kubeconfigEnvVar, ...(targetContainer && { targetContainer }) };
}

/** Why no review can start. The Pod itself comes before the permissions. */
export function unavailableReason({ available, blockedReason, permissions }: DebugContainerState): string | null {
	if (available) return null;
	return blockedReason ?? permissions.find(({ allowed }) => !allowed)?.reason ?? "This Pod cannot get a debug container.";
}

export interface ReviewSection {
	title: string;
	/** Facts to weigh before confirming. */
	caution?: boolean;
	lines: { label?: string; value: string }[];
}

export function reviewSections(preview: DebugContainerPreview): ReviewSection[] {
	const { container, image, command, processNamespace, profile, security, admissionChanges, warnings, permissions } = preview;
	const sections: ReviewSection[] = [
		{
			title: "Container",
			lines: [
				{ label: "Name", value: container },
				{ label: "Image", value: image },
				{ label: "Command", value: command.join(" ") },
				{ label: "Process namespace", value: processNamespace },
			],
		},
		{
			title: "Security",
			lines: [
				{ label: "Profile", value: PROFILES.find(({ value }) => value === profile)?.label ?? profile },
				...security.map(({ field, value }) => ({ label: field, value })),
			],
		},
		{ title: "Changed by admission", caution: true, lines: admissionChanges.map((value) => ({ value })) },
		{ title: "Before you confirm", caution: true, lines: warnings.map((value) => ({ value })) },
		{ title: "Permissions", lines: permissions.map(({ requiredPermission, reason }) => ({ label: requiredPermission, value: reason })) },
	];
	return sections.filter(({ lines }) => lines.length > 0);
}

export function statusText({ phase, reason, exitCode }: DebugContainerStatus): string {
	switch (phase) {
		case "pending": return "Pending";
		case "waiting": return reason ?? "Waiting";
		case "running": return "Running";
		case "terminated": return exitCode === undefined ? "Ended" : `Exited with code ${exitCode}`;
	}
}

/** The image, and whose processes the container sees when they are not only its own. */
export function containerFacts({ image, targetContainer }: DebugContainerStatus, hostProcesses: boolean): string {
	if (hostProcesses) return `${image} · sees every process on the Node`;
	return targetContainer ? `${image} · sees the processes of ${targetContainer}` : image;
}

export function statusTone({ phase, failing, exitCode }: DebugContainerStatus) {
	if (failing || (phase === "terminated" && exitCode)) return "error" as const;
	if (phase === "running") return "success" as const;
	return phase === "terminated" ? "neutral" as const : "warning" as const;
}

/** A debug container never restarts, so running and terminated end the wait. */
export const isStarting = ({ phase }: DebugContainerStatus) => phase === "pending" || phase === "waiting";

/** A read and when it returned. */
interface Read<T> {
	data: T;
	at: number;
}
export type Observations = ReadonlyMap<string, DebugContainerObservation>;

/** The Pod's debug containers, each as the later read reported it. */
export function debugContainers(state: Read<DebugContainerState> | null, observed: Read<Observations> | null): DebugContainerStatus[] {
	const rows = new Map(state?.data.debugContainers.map((row) => [row.name, row]));
	for (const [name, { container }] of observed?.data ?? []) {
		// Kubernetes cannot remove one, so a container that either read shows is in the Pod.
		if (container && (!rows.has(name) || (observed?.at ?? 0) >= (state?.at ?? 0))) rows.set(name, container);
	}
	return [...rows.values()];
}

/** The containers whose status is read by name: those still starting, and the one just requested. */
export function watchedContainers(state: DebugContainerState | undefined, requested: string | undefined): string[] {
	const starting = state?.debugContainers.filter(isStarting).map(({ name }) => name) ?? [];
	return [...new Set(requested ? [...starting, requested] : starting)].sort();
}

/** Another Pod has the name, or none does. */
export function lostPod(observed: Observations | undefined): string | null {
	const pods = [...(observed?.values() ?? [])].map(({ pod }) => pod);
	if (pods.includes("replaced")) return REPLACED;
	return pods.includes("gone") ? GONE : null;
}

/** False once nothing can change. A container that fails to start, or that did not arrive, is read less often. */
export function pollInterval(observed: Observations | undefined): number | false {
	if (!observed) return POLL_MS;
	if (lostPod(observed)) return false;
	const rows = [...observed.values()].map(({ container }) => container);
	if (rows.some((row) => row && isStarting(row) && !row.failing)) return POLL_MS;
	return rows.some((row) => !row || isStarting(row)) ? SLOW_POLL_MS : false;
}

export const missingText = (name: string) => `The Pod does not have ${name}. A request that is still on its way can add it later.`;
