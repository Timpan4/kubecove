/** Mirrors `rust/crates/models/src/debug_containers.rs`: reviewed ephemeral debug containers (ADR 0048). */

import type { PodExecTerminalSize } from "./types";

/** The exact Pod the user is looking at. A Pod that took over its name is refused. */
export interface DebugPodTarget {
	clusterContext: string;
	namespace: string;
	podName: string;
	podUid: string;
}

/** `/bin/sh` or `/bin/bash`. A debug container starts with nothing else. */
export type DebugShell = "sh" | "bash";

/**
 * - `general` adds `SYS_PTRACE`, for tracing processes of the target container.
 * - `baseline` sets no security context of its own.
 * - `restricted` meets the restricted Pod Security Standard and does not run as root.
 */
export type DebugProfile = "general" | "baseline" | "restricted";

export interface DebugContainerStateRequest {
	target: DebugPodTarget;
	kubeconfigEnvVar?: string;
}

export interface DebugContainerRequest {
	target: DebugPodTarget;
	/** One of the state's `images` or a typed reference. */
	image: string;
	/** The container whose process namespace the debug container joins. Absent for none. */
	targetContainer?: string;
	shell: DebugShell;
	profile: DebugProfile;
	kubeconfigEnvVar?: string;
}

export interface DebugContainerConfirmation {
	reviewId: string;
}

export interface DebugContainerStatusRequest {
	target: DebugPodTarget;
	container: string;
	kubeconfigEnvVar?: string;
}

/** Joins the running shell of one debug container. Any other container is refused. */
export interface DebugAttachRequest {
	target: DebugPodTarget;
	container: string;
	terminalSize: PodExecTerminalSize;
	kubeconfigEnvVar?: string;
}

export interface DebugContainerState {
	target: DebugPodTarget;
	/** True when the Pod allows it and Kubernetes permits it. */
	available: boolean;
	/** Why the Pod itself rules it out, such as a mirror Pod. */
	blockedReason?: string;
	permissions: DebugPermission[];
	/** The vetted images, with the first one as the default. */
	images: DebugImage[];
	targetContainers: DebugTargetContainer[];
	/** The container to preselect. Absent when the Pod lists none. */
	defaultTargetContainer?: string;
	/** The Pod's containers already share one process namespace. */
	sharesProcessNamespace: boolean;
	/** The Pod sets `hostPID`: a debug container sees every process on the Node, whatever its target. */
	hostProcesses: boolean;
	/** Every ephemeral container in the Pod, also those made by other tools. */
	debugContainers: DebugContainerStatus[];
}

export interface DebugPermission {
	allowed: boolean;
	reason: string;
	/** Such as `patch pods/ephemeralcontainers`. */
	requiredPermission: string;
}

export interface DebugImage {
	reference: string;
	/** What the image is for, in a few words. */
	purpose: string;
	shells: DebugShell[];
}

export interface DebugTargetContainer {
	name: string;
	running: boolean;
}

/** `pending`: in the Pod spec, not reported by the kubelet yet. `terminated` never restarts. */
export type DebugContainerPhase = "pending" | "waiting" | "running" | "terminated";

export interface DebugContainerStatus {
	name: string;
	image: string;
	targetContainer?: string;
	phase: DebugContainerPhase;
	/** The kubelet's own reason and message. */
	reason?: string;
	message?: string;
	/** The kubelet reports a failure to start, such as an image that cannot be pulled. */
	failing: boolean;
	startedAt?: string;
	finishedAt?: string;
	exitCode?: number;
	/** Running with an open terminal. */
	attachable: boolean;
}

/** One read of the Pod for one debug container. */
export interface DebugContainerObservation {
	/** `replaced`: another Pod has the name now. */
	pod: "current" | "replaced" | "gone";
	/** Absent when the Pod does not have the container at `observedAt`. */
	container?: DebugContainerStatus;
	observedAt: string;
}

/** One security setting as the server dry run returned it. */
export interface DebugSecuritySetting {
	field: string;
	value: string;
}

export interface DebugContainerPreview {
	reviewId: string;
	target: DebugPodTarget;
	resourceVersion: string;
	/** Chosen by Rust. It identifies the container also after a lost answer. */
	container: string;
	/** As the server dry run returned it. */
	image: string;
	command: string[];
	profile: DebugProfile;
	targetContainer?: string;
	/** Whose processes the shell sees, as text: `Node`, a container or `Not shared`. */
	processNamespace: string;
	/** What is added to the Pod, in one or two sentences. */
	effect: string;
	/** That the container stays until the Pod is deleted. Always show it before confirming. */
	persistence: string;
	/** The security context as the server dry run returned it. Empty when the container has none. */
	security: DebugSecuritySetting[];
	/** Fields that admission changed or added, by name only. */
	admissionChanges: string[];
	/** Facts to read before confirming, most important first. */
	warnings: string[];
	permissions: DebugPermission[];
}

export interface DebugContainerResult {
	target: DebugPodTarget;
	container: string;
	/** `accepted`: the container is in the Pod spec. `unconfirmed`: the answer was lost. */
	submission: "accepted" | "unconfirmed";
	message: string;
	/** When the write was sent. */
	submittedAt: string;
}
