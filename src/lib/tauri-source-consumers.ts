import type { SourceConsumers, SourceConsumersScope, SourceConsumersTarget } from "./source-consumers-types";
import { cancellableArg, kubeconfigArg } from "./tauri-args";
import type { TauriClient } from "./tauri-runtime";
import type { CancellableRequest } from "./types";

/** Finds everything that takes content from a source, in its own context and the ones in `scope`. */
export async function getSourceConsumers(
	client: TauriClient,
	clusterContext: string,
	target: SourceConsumersTarget,
	scope: SourceConsumersScope,
	kubeconfigEnvVar?: string,
	cancellable?: CancellableRequest,
): Promise<SourceConsumers> {
	return client.invoke<SourceConsumers>("get_source_consumers", {
		clusterContext,
		target,
		scope,
		...kubeconfigArg(kubeconfigEnvVar),
		...cancellableArg(cancellable),
	});
}
