import type { DeliveryTraceTarget } from "@/lib/delivery-types";
import { finiteRead } from "@/lib/finite-read-lifecycle";
import { queryKeys } from "@/lib/queryKeys";
import { getDeliveryTrace, type TauriClient } from "@/lib/tauri";
import type { ResourceSummary } from "@/lib/types";

/** The one trace read that the Delivery section and the Argo CD tab's pointer to it share. */
export function deliveryTraceQuery(client: TauriClient, resource: ResourceSummary, target: DeliveryTraceTarget, source: string | undefined) {
	return {
		...finiteRead({
			queryKey: queryKeys.deliveryTrace(resource, source, target.uid),
			label: "detail.delivery",
			read: (cancellable) => getDeliveryTrace(client, resource.cluster, target, source, cancellable),
		}),
		retry: false,
		staleTime: 30_000,
	};
}
