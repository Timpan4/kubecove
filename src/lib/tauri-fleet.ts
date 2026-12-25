import type { CancellableRequest } from "./cancellation-types";
import type { FleetApiReport, FleetContextReport } from "./fleet-types";
import { cancellableArg, kubeconfigArg } from "./tauri-args";
import type { TauriClient } from "./tauri-runtime";

interface FleetScope {
	clusterContext: string;
	/** Searched only for lists that the user may not read in the whole context. */
	namespaces: string[];
	kubeconfigEnvVar?: string;
}

/** Reads one context. Call it once per context, so a slow or offline one holds no other. */
export async function getFleetContext(
	client: TauriClient,
	{ clusterContext, namespaces, kubeconfigEnvVar }: FleetScope,
	/** Lists TLS Secrets for their end dates. Pass true only after the user asked for it. */
	includeTlsSecrets: boolean,
	cancellable?: CancellableRequest,
): Promise<FleetContextReport> {
	return client.invoke<FleetContextReport>("get_fleet_context", {
		clusterContext,
		namespaces,
		includeTlsSecrets,
		...kubeconfigArg(kubeconfigEnvVar),
		...cancellableArg(cancellable),
	});
}

/** Reads one context against `targetVersion`, or against the minor version after its own. */
export async function getFleetApiCompatibility(
	client: TauriClient,
	{ clusterContext, namespaces, kubeconfigEnvVar }: FleetScope,
	targetVersion?: string,
	cancellable?: CancellableRequest,
): Promise<FleetApiReport> {
	return client.invoke<FleetApiReport>("get_fleet_api_compatibility", {
		clusterContext,
		namespaces,
		...(targetVersion && { targetVersion }),
		...kubeconfigArg(kubeconfigEnvVar),
		...cancellableArg(cancellable),
	});
}
