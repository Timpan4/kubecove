import type {
	DebugAttachRequest,
	DebugContainerConfirmation,
	DebugContainerObservation,
	DebugContainerPreview,
	DebugContainerRequest,
	DebugContainerResult,
	DebugContainerState,
	DebugContainerStateRequest,
	DebugContainerStatusRequest,
} from "./debug-containers-types";
import type { StreamChannel } from "./stream-channel";
import { sanitizeKubeconfigRequest } from "./tauri-args";
import type { TauriClient } from "./tauri-runtime";
import type { PodExecSessionMessage, PodExecSessionSummary } from "./types";

/** Whether this Pod can get a debug container, the choices, and the ephemeral containers it has. */
export async function getDebugContainerState(client: TauriClient, request: DebugContainerStateRequest): Promise<DebugContainerState> {
	return client.invoke<DebugContainerState>("get_debug_container_state", { request: sanitizeKubeconfigRequest(request) });
}

/** Starts a review and replaces the pending one. Nothing is written. */
export async function previewDebugContainer(client: TauriClient, request: DebugContainerRequest): Promise<DebugContainerPreview> {
	return client.invoke<DebugContainerPreview>("preview_debug_container", { request: sanitizeKubeconfigRequest(request) });
}

/** Adds the reviewed container once. Never call it again for the same review, also after an error. */
export async function executeDebugContainer(client: TauriClient, confirmation: DebugContainerConfirmation): Promise<DebugContainerResult> {
	return client.invoke<DebugContainerResult>("execute_debug_container", { confirmation });
}

/** Reads one debug container, also to find out what became of an unconfirmed request. */
export async function getDebugContainerStatus(client: TauriClient, request: DebugContainerStatusRequest): Promise<DebugContainerObservation> {
	return client.invoke<DebugContainerObservation>("get_debug_container_status", { request: sanitizeKubeconfigRequest(request) });
}

/**
 * Attaches to the running shell. The session is a Pod exec session with `attach: true`: input,
 * resize, stop and list use the exec commands. Stopping it detaches and leaves the shell running.
 */
export async function startDebugAttachSession(
	client: TauriClient,
	request: DebugAttachRequest,
	channel: StreamChannel<PodExecSessionMessage>,
): Promise<PodExecSessionSummary> {
	return client.invoke<PodExecSessionSummary>("start_debug_attach_session", { request: sanitizeKubeconfigRequest(request), channel });
}
