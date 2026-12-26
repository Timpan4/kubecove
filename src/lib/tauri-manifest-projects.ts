import type {
	ManifestCompareRequest,
	ManifestComparison,
	ManifestLiveComparison,
	ManifestLiveComparisonRequest,
	ManifestOwnerRequest,
	ManifestOwnership,
	ManifestProjectInspection,
	ManifestProjectRequest,
} from "./manifest-projects-types";
import { sanitizeKubeconfigRequest } from "./tauri-args";
import type { TauriClient } from "./tauri-runtime";

/** Reads and renders the picked files without a cluster. Problems in the files are diagnostics, not errors. */
export async function inspectManifestProject(client: TauriClient, request: ManifestProjectRequest): Promise<ManifestProjectInspection> {
	return client.invoke<ManifestProjectInspection>("inspect_manifest_project", { request });
}

/** Compares two entries or two values files without a cluster. */
export async function compareManifestEntries(client: TauriClient, request: ManifestCompareRequest): Promise<ManifestComparison> {
	return client.invoke<ManifestComparison>("compare_manifest_entries", { request });
}

/** Reads one live object and names the source to edit. Competing sources stay `ambiguous`. */
export async function resolveManifestOwner(client: TauriClient, request: ManifestOwnerRequest): Promise<ManifestOwnership> {
	return client.invoke<ManifestOwnership>("resolve_manifest_owner", { request: sanitizeKubeconfigRequest(request) });
}

/** Sends one server dry run and one read. Nothing is written. Each part carries its own state. */
export async function compareManifestWithLive(client: TauriClient, request: ManifestLiveComparisonRequest): Promise<ManifestLiveComparison> {
	return client.invoke<ManifestLiveComparison>("compare_manifest_with_live", { request: sanitizeKubeconfigRequest(request) });
}
