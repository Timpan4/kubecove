import type { ProfileTarget, ResourceProfile } from "./profile-types";
import { cancellableArg, kubeconfigArg } from "./tauri-args";
import type { TauriClient } from "./tauri-runtime";
import type { CancellableRequest } from "./types";

/** Reads an object's bundled profile, or what leads to a workload. Null when neither exists. */
export async function getResourceProfile(
	client: TauriClient,
	clusterContext: string,
	target: ProfileTarget,
	kubeconfigEnvVar?: string,
	cancellable?: CancellableRequest,
): Promise<ResourceProfile | null> {
	return client.invoke<ResourceProfile | null>("get_resource_profile", {
		clusterContext,
		target,
		...kubeconfigArg(kubeconfigEnvVar),
		...cancellableArg(cancellable),
	});
}
