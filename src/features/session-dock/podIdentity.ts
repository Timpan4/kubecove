import type { QueryClient } from "@tanstack/svelte-query";
import { readResourceDetails } from "@/features/resource-detail/resourceDetailReadSpec";
import { finiteRead } from "@/lib/finite-read-lifecycle";
import { queryKeys } from "@/lib/queryKeys";
import { getSettingsSnapshot } from "@/lib/settings-store";
import type { TauriClient } from "@/lib/tauri";
import type { AppError, ResourceDetailsFull, ResourceSummary } from "@/lib/types";

/** Whether the Pod a session started in still exists. Unknown is never shown as current. */
export type PodState = "current" | "replaced" | "gone" | "unknown";

export function detailsUid(details: Pick<ResourceDetailsFull, "summary" | "metadata">): string | undefined {
	const uid = details.summary.uid ?? details.metadata?.uid;
	return uid && String(uid) === uid ? uid : undefined;
}

export function podStateFromRead(startedUid: string | undefined, currentUid: string | undefined): PodState {
	if (!startedUid || !currentUid) return "unknown";
	return startedUid === currentUid ? "current" : "replaced";
}

function isNotFound<Cause>(cause: Cause): boolean {
	return cause instanceof Object && "kind" in cause && cause.kind === ("notFound" satisfies AppError["kind"]);
}

export async function readPodState(
	client: TauriClient,
	queryClient: QueryClient,
	target: { resource: ResourceSummary; podUid?: string; kubeconfigSourceKey?: string },
): Promise<PodState> {
	const { resource, podUid, kubeconfigSourceKey } = target;
	const { yamlViewModeDefault: yamlViewMode, yamlEncodingDefault: yamlEncoding } = getSettingsSnapshot();
	try {
		const details = await queryClient.fetchQuery({
			...finiteRead({
				queryKey: [...queryKeys.resourceDetails(resource, kubeconfigSourceKey), "session-dock"],
				label: "dock.pod",
				read: (cancellable) =>
					readResourceDetails(client, resource, { kubeconfigSourceKey, yamlViewMode, yamlEncoding, cancellable }),
			}),
			retry: false,
			staleTime: 0,
			gcTime: 0,
		});
		const state = podStateFromRead(podUid, detailsUid(details));
		if (state === "replaced") {
			// A reopened pane must read the new UID, even inside the details cache's freshness window.
			// Leave mounted panes alone so an open session never moves to the replacement.
			void queryClient.invalidateQueries({
				queryKey: queryKeys.resourceDetailsScope(resource, kubeconfigSourceKey),
				refetchType: "none",
			});
		}
		return state;
	} catch (cause) {
		return isNotFound(cause) ? "gone" : "unknown";
	}
}

export const POD_STATE_LABELS = new Map<PodState, string>([
	["replaced", "Pod replaced"],
	["gone", "Pod gone"],
]);

export const POD_STATE_NOTES = new Map<PodState, string>([
	["replaced", "Pod replaced. This session belonged to the earlier Pod. Open the new Pod to start another."],
	["gone", "This Pod no longer exists."],
	["unknown", "Could not check whether this Pod was replaced."],
]);
