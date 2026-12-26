import type { AccessExplanation, AccessExplanationRequest, CapacityChain, CapacityChainRequest } from "./access-capacity-types";
import { cancellableArg, sanitizeKubeconfigRequest } from "./tauri-args";
import type { TauriClient } from "./tauri-runtime";
import type { CancellableRequest } from "./types";

/** Asks for a fresh decision on one operation as the current identity, with the RBAC objects that bear on it. */
export async function getAccessExplanation(client: TauriClient, request: AccessExplanationRequest, cancellable?: CancellableRequest): Promise<AccessExplanation> {
	return client.invoke<AccessExplanation>("get_access_explanation", { request: sanitizeKubeconfigRequest(request), ...cancellableArg(cancellable) });
}

/** Follows a Pod or workload to its autoscalers, quotas and nodes. Reads all nodes and Pods, so call it on request. */
export async function getCapacityChain(client: TauriClient, request: CapacityChainRequest, cancellable?: CancellableRequest): Promise<CapacityChain> {
	return client.invoke<CapacityChain>("get_capacity_chain", { request: sanitizeKubeconfigRequest(request), ...cancellableArg(cancellable) });
}
