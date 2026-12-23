import type { QueryClient } from "@tanstack/svelte-query";
import { getSettingsSnapshot } from "@/lib/settings-store";
import type { StorageObject } from "@/lib/storage-diagnosis";
import { getResourceDetails, isAppError, type TauriClient } from "@/lib/tauri";
import type { CancellableRequest, ResourceDetailsFull, ResourceSummary } from "@/lib/types";
import { buildResourceDetailReadSpec } from "./resourceDetailReadSpec";

const REPLACED = "The original object is unavailable or has been replaced.";

type Target = { ok: true; resource: ResourceSummary; keep: () => void } | { ok: false; message: string };

/** The read object is the one the diagnosis named. A recreated object has the same name and another UID. */
export function isStorageObject(object: StorageObject, cluster: string, { summary, metadata }: ResourceDetailsFull): boolean {
	return summary.cluster === cluster && summary.kind === object.kind && summary.name === object.name &&
		(summary.namespace ?? null) === object.namespace &&
		(object.uid === null || object.uid === (metadata?.uid ?? summary.uid));
}

/** Reads the object a diagnosis names in the same context. `keep` stores the read for its detail panel. */
export async function readStorageObject(
	client: TauriClient,
	cache: QueryClient,
	cluster: string,
	object: StorageObject,
	source: string | undefined,
	request: CancellableRequest,
): Promise<Target> {
	try {
		const details = await getResourceDetails(client, cluster, object.kind, object.name, object.namespace ?? undefined, source, request);
		if (!isStorageObject(object, cluster, details)) return { ok: false, message: REPLACED };
		return {
			ok: true,
			resource: details.summary,
			keep() {
				const { yamlViewModeDefault, yamlEncodingDefault } = getSettingsSnapshot();
				const spec = buildResourceDetailReadSpec(details.summary, source, yamlViewModeDefault, yamlEncodingDefault);
				cache.setQueryData(spec.detailsQueryKey, details);
			},
		};
	} catch (cause) {
		const kind = isAppError(cause) ? cause.kind : undefined;
		if (kind === "notFound") return { ok: false, message: REPLACED };
		return { ok: false, message: kind === "forbidden" ? `Permission denied to get this ${object.kind}.` : `Could not read this ${object.kind}.` };
	}
}
