import type { ProfileTarget, ResourceProfile } from "../../../src/lib/profile-types";
import { profileObjects, scriptedProfiles } from "../../../src/lib/tauri-dev-mock-profile";
import type { createDevMockTauriClient } from "../../../src/lib/tauri-dev-mocks";
import type { ResourceDetailsFull } from "../../../src/lib/types";

/** The resource profiles of the browser mocks by `apiVersion/Kind/namespace/name`, and the details of the objects only a profile opens. */
export async function exportProfiles(client: ReturnType<typeof createDevMockTauriClient>) {
	const clusterContext = "mock-dev";
	const profiles: Record<string, ResourceProfile> = {};
	for (const key of scriptedProfiles()) {
		const [kind, namespace, name] = key.split("/").slice(-3);
		const apiVersion = key.slice(0, -`/${kind}/${namespace}/${name}`.length);
		const target: ProfileTarget = { apiVersion, kind, namespace, name };
		profiles[key] = await client.invoke<ResourceProfile>("get_resource_profile", { clusterContext, target });
	}
	const details: ResourceDetailsFull[] = [];
	for (const { kind, name, namespace } of profileObjects) {
		details.push(await client.invoke<ResourceDetailsFull>("get_resource_details", { clusterContext, kind, name, namespace }));
	}
	return { profiles, details };
}
