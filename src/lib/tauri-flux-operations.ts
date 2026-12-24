import type {
	FluxOperationConfirmation,
	FluxOperationPreview,
	FluxOperationRequest,
	FluxOperationResult,
	FluxOperationState,
	FluxOperationStateRequest,
} from "./flux-operations-types";
import { sanitizeKubeconfigRequest } from "./tauri-args";
import type { TauriClient } from "./tauri-runtime";

/** Which operations this kind has, and why each one is or is not available now. */
export async function getFluxOperationState(client: TauriClient, request: FluxOperationStateRequest): Promise<FluxOperationState> {
	return client.invoke<FluxOperationState>("get_flux_operation_state", { request: sanitizeKubeconfigRequest(request) });
}

/** Starts a review and replaces the pending one. Nothing is written. */
export async function previewFluxOperation(client: TauriClient, request: FluxOperationRequest): Promise<FluxOperationPreview> {
	return client.invoke<FluxOperationPreview>("preview_flux_operation", { request: sanitizeKubeconfigRequest(request) });
}

/** Writes the reviewed request once. Never call it again for the same review, also after an error. */
export async function executeFluxOperation(client: TauriClient, confirmation: FluxOperationConfirmation): Promise<FluxOperationResult> {
	return client.invoke<FluxOperationResult>("execute_flux_operation", { confirmation });
}
