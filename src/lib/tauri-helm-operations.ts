import type {
	HelmChartDetails,
	HelmChartFetchRequest,
	HelmChartFile,
	HelmChartSearchRequest,
	HelmChartSearchResult,
	HelmChartSource,
	HelmChartSourceApproval,
	HelmChartSourceRequest,
	HelmChartVersion,
	HelmChartVersionsRequest,
	HelmOperationConfirmation,
	HelmOperationPreview,
	HelmOperationRequest,
	HelmOperationRun,
	HelmOperationRunRequest,
	HelmOperationState,
	HelmOperationStateRequest,
} from "./helm-operations-types";
import { sanitizeKubeconfigRequest } from "./tauri-args";
import type { TauriClient } from "./tauri-runtime";

/** Revisions, owners and what each operation allows. Also answers for a release that does not exist yet. */
export async function getHelmOperationState(client: TauriClient, request: HelmOperationStateRequest): Promise<HelmOperationState> {
	return client.invoke<HelmOperationState>("get_helm_operation_state", { request: sanitizeKubeconfigRequest(request) });
}

/** Renders and reviews the operation and replaces the pending review. Nothing is written. */
export async function previewHelmOperation(client: TauriClient, request: HelmOperationRequest): Promise<HelmOperationPreview> {
	return client.invoke<HelmOperationPreview>("preview_helm_operation", { request: sanitizeKubeconfigRequest(request) });
}

/** Starts the reviewed operation once. Never call it again for the same review, also after an error. */
export async function startHelmOperation(client: TauriClient, confirmation: HelmOperationConfirmation): Promise<HelmOperationRun> {
	return client.invoke<HelmOperationRun>("start_helm_operation", { confirmation });
}

export async function getHelmOperationRun(client: TauriClient, request: HelmOperationRunRequest): Promise<HelmOperationRun> {
	return client.invoke<HelmOperationRun>("get_helm_operation_run", { request });
}

/** The runs of this session, newest first. Read them after a reconnect instead of starting again. */
export async function listHelmOperationRuns(client: TauriClient): Promise<HelmOperationRun[]> {
	return client.invoke<HelmOperationRun[]>("list_helm_operation_runs");
}

/** The write in flight still finishes. Later ones are not started and the release is recorded as failed. */
export async function stopHelmOperationRun(client: TauriClient, request: HelmOperationRunRequest): Promise<HelmOperationRun> {
	return client.invoke<HelmOperationRun>("stop_helm_operation_run", { request });
}

export async function listHelmChartSources(client: TauriClient): Promise<HelmChartSource[]> {
	return client.invoke<HelmChartSource[]>("list_helm_chart_sources");
}

/** Approves one repository or registry for this session. It contacts only that address. */
export async function approveHelmChartSource(client: TauriClient, request: HelmChartSourceApproval): Promise<HelmChartSource> {
	return client.invoke<HelmChartSource>("approve_helm_chart_source", { request });
}

export async function removeHelmChartSource(client: TauriClient, request: HelmChartSourceRequest): Promise<HelmChartSource[]> {
	return client.invoke<HelmChartSource[]>("remove_helm_chart_source", { request });
}

/** A registry has no chart list, so this answers for a repository only. */
export async function searchHelmCharts(client: TauriClient, request: HelmChartSearchRequest): Promise<HelmChartSearchResult> {
	return client.invoke<HelmChartSearchResult>("search_helm_charts", { request });
}

export async function listHelmChartVersions(client: TauriClient, request: HelmChartVersionsRequest): Promise<HelmChartVersion[]> {
	return client.invoke<HelmChartVersion[]>("list_helm_chart_versions", { request });
}

/** Downloads one chart version. The session holds it, and a review names it by its digest. */
export async function fetchHelmChart(client: TauriClient, request: HelmChartFetchRequest): Promise<HelmChartDetails> {
	return client.invoke<HelmChartDetails>("fetch_helm_chart", { request });
}

/** Hands a chart archive that the user picked to the session. */
export async function loadHelmChartFile(client: TauriClient, request: HelmChartFile): Promise<HelmChartDetails> {
	return client.invoke<HelmChartDetails>("load_helm_chart_file", { request });
}
