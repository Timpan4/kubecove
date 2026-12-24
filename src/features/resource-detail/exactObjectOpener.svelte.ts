import type { QueryClient } from "@tanstack/svelte-query";
import { createFiniteReadRequest } from "@/lib/finite-read-lifecycle";
import { getSettingsSnapshot } from "@/lib/settings-store";
import { cancelBackendRequests, getResourceDetails, isAppError, type TauriClient } from "@/lib/tauri";
import type { ResourceSummary } from "@/lib/types";
import { buildResourceDetailReadSpec } from "./resourceDetailReadSpec";

interface ExactObject {
	cluster: string;
	kind: string;
	name: string;
	namespace?: string | null;
	uid?: string | null;
}

/** Reads the exact object first, so a replaced or deleted one is reported here instead of opened. */
export class ExactObjectOpener {
	/** The read that runs, or empty. */
	opening = $state("");
	error = $state("");
	#cache: QueryClient;
	#read: () => { client: TauriClient; kubeconfigSourceKey?: string };

	constructor(cache: QueryClient, read: () => { client: TauriClient; kubeconfigSourceKey?: string }) {
		this.#cache = cache;
		this.#read = read;
	}

	async open(target: ExactObject, opened: (resource: ResourceSummary) => void) {
		if (this.opening) return;
		const request = createFiniteReadRequest("exact-object", "exact-object");
		this.opening = request.requestId;
		this.error = "";
		const { client, kubeconfigSourceKey: source } = this.#read();
		// Another source can hold another object with the same name.
		const superseded = () => this.opening !== request.requestId || this.#read().kubeconfigSourceKey !== source;
		try {
			const details = await getResourceDetails(client, target.cluster, target.kind, target.name,
				target.namespace ?? undefined, source, { ...request, cancelScope: request.requestId });
			if (superseded()) return;
			const { summary } = details;
			if (target.uid && summary.uid !== target.uid) {
				this.error = `${target.kind} ${target.name} has been replaced.`;
				return;
			}
			// The panel that opens shows this read instead of starting the same one again.
			const { yamlViewModeDefault, yamlEncodingDefault } = getSettingsSnapshot();
			this.#cache.setQueryData(buildResourceDetailReadSpec(summary, source, yamlViewModeDefault, yamlEncodingDefault).detailsQueryKey, details);
			opened(summary);
		} catch (cause) {
			if (superseded()) return;
			const kind = isAppError(cause) ? cause.kind : undefined;
			this.error = kind === "notFound" ? `${target.kind} ${target.name} no longer exists.`
				: kind === "forbidden" ? `Permission denied for ${target.kind} ${target.name}.`
				: `Could not read ${target.kind} ${target.name}.`;
		} finally {
			if (this.opening === request.requestId) this.opening = "";
		}
	}

	dispose() {
		if (this.opening) void cancelBackendRequests(this.#read().client, this.opening).catch(() => {});
		this.opening = "";
	}
}
