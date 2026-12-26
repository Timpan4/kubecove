import type { CancellableRequest } from "./cancellation-types";
import type { ArgoAdminInventory, FluxAdminExport, FluxAdminExportRequest, FluxAdminInventory, GitOpsAdminRequest, GitOpsSharedFailures } from "./gitops-admin-types";
import type { PlanPreview } from "./plans-types";
import { cancellableArg, kubeconfigArg, sanitizeKubeconfigRequest } from "./tauri-args";
import type { TauriClient } from "./tauri-runtime";

/** `namespaces` are searched only where a list across all namespaces is denied. */
export async function getGitOpsSharedFailures(client: TauriClient, clusterContext: string, namespaces: string[], kubeconfigEnvVar?: string, cancellable?: CancellableRequest): Promise<GitOpsSharedFailures> {
	return client.invoke<GitOpsSharedFailures>("get_gitops_shared_failures", { clusterContext, namespaces, ...kubeconfigArg(kubeconfigEnvVar), ...cancellableArg(cancellable) });
}

/** Read it only when the user opens the administration. */
export async function getArgoAdminInventory(client: TauriClient, clusterContext: string, namespaces: string[], kubeconfigEnvVar?: string, cancellable?: CancellableRequest): Promise<ArgoAdminInventory> {
	return client.invoke<ArgoAdminInventory>("get_argo_admin_inventory", { clusterContext, namespaces, ...kubeconfigArg(kubeconfigEnvVar), ...cancellableArg(cancellable) });
}

/** Read it only when the user opens the administration. */
export async function getFluxAdminInventory(client: TauriClient, clusterContext: string, namespaces: string[], kubeconfigEnvVar?: string, cancellable?: CancellableRequest): Promise<FluxAdminInventory> {
	return client.invoke<FluxAdminInventory>("get_flux_admin_inventory", { clusterContext, namespaces, ...kubeconfigArg(kubeconfigEnvVar), ...cancellableArg(cancellable) });
}

/** Replaces the pending Plan review. Nothing is written until `startPlan` confirms it. */
export async function previewGitOpsAdministration(client: TauriClient, request: GitOpsAdminRequest): Promise<PlanPreview> {
	return client.invoke<PlanPreview>("preview_gitops_administration", { request: sanitizeKubeconfigRequest(request) });
}

/** Writes files for the owning repository. Nothing is applied. */
export async function exportFluxAdministration(client: TauriClient, request: FluxAdminExportRequest): Promise<FluxAdminExport> {
	return client.invoke<FluxAdminExport>("export_flux_administration", { request: sanitizeKubeconfigRequest(request) });
}
