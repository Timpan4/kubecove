import type { ProfileCompatibility, ProfileSummary, ProfileTarget, ResourceProfile } from "./profile-types";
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

/** The bundled profiles. Contacts no cluster. */
export async function listResourceProfiles(client: TauriClient): Promise<ProfileSummary[]> {
	return client.invoke<ProfileSummary[]>("list_resource_profiles");
}

/** Checks what a context has of a profile's reads. No `namespaces` means all. */
export async function previewResourceProfile(
	client: TauriClient,
	clusterContext: string,
	profileId: string,
	namespaces: string[],
	kubeconfigEnvVar?: string,
	cancellable?: CancellableRequest,
): Promise<ProfileCompatibility> {
	return client.invoke<ProfileCompatibility>("preview_resource_profile", {
		clusterContext,
		profileId,
		namespaces,
		...kubeconfigArg(kubeconfigEnvVar),
		...cancellableArg(cancellable),
	});
}
