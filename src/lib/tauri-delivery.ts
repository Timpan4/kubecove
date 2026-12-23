import type { DeliveryTrace, DeliveryTraceTarget } from "./delivery-types";
import { cancellableArg, kubeconfigArg } from "./tauri-args";
import type { TauriClient } from "./tauri-runtime";
import type { CancellableRequest } from "./types";

/** Traces what a workload runs, who claims it, what was last applied and what holds the next change. */
export async function getDeliveryTrace(
	client: TauriClient,
	clusterContext: string,
	target: DeliveryTraceTarget,
	kubeconfigEnvVar?: string,
	cancellable?: CancellableRequest,
): Promise<DeliveryTrace> {
	return client.invoke<DeliveryTrace>("get_delivery_trace", {
		clusterContext,
		target,
		...kubeconfigArg(kubeconfigEnvVar),
		...cancellableArg(cancellable),
	});
}
