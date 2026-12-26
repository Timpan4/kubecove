import type {
	CostAllocation,
	CostAllocationRequest,
	ExternalProviderCheck,
	ExternalProviderList,
	ExternalProviderListRequest,
	ExternalProviderProfile,
	ExternalProviderRequest,
	ExternalProviderSaveRequest,
	MetricHistory,
	MetricHistoryRequest,
} from "./external-metrics-types";
import { cancellableArg, sanitizeKubeconfigRequest } from "./tauri-args";
import type { TauriClient } from "./tauri-runtime";
import type { CancellableRequest } from "./types";

/** The providers of one cluster context. It contacts no provider. */
export async function listExternalProviders(client: TauriClient, request: ExternalProviderListRequest): Promise<ExternalProviderList> {
	return client.invoke<ExternalProviderList>("list_external_providers", { request: sanitizeKubeconfigRequest(request) });
}

export async function saveExternalProvider(client: TauriClient, request: ExternalProviderSaveRequest): Promise<ExternalProviderProfile> {
	return client.invoke<ExternalProviderProfile>("save_external_provider", { request: sanitizeKubeconfigRequest(request) });
}

/** Also deletes the stored credential. */
export async function removeExternalProvider(client: TauriClient, request: ExternalProviderRequest): Promise<void> {
	await client.invoke<null>("remove_external_provider", { request: sanitizeKubeconfigRequest(request) });
}

export async function checkExternalProvider(client: TauriClient, request: ExternalProviderRequest, cancellable?: CancellableRequest): Promise<ExternalProviderCheck> {
	return client.invoke<ExternalProviderCheck>("check_external_provider", { request: sanitizeKubeconfigRequest(request), ...cancellableArg(cancellable) });
}

export async function getMetricHistory(client: TauriClient, request: MetricHistoryRequest, cancellable?: CancellableRequest): Promise<MetricHistory> {
	return client.invoke<MetricHistory>("get_metric_history", { request: sanitizeKubeconfigRequest(request), ...cancellableArg(cancellable) });
}

export async function getCostAllocation(client: TauriClient, request: CostAllocationRequest, cancellable?: CancellableRequest): Promise<CostAllocation> {
	return client.invoke<CostAllocation>("get_cost_allocation", { request: sanitizeKubeconfigRequest(request), ...cancellableArg(cancellable) });
}
