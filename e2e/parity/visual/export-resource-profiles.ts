import { profileCatalog, profileCheck } from "../../../src/lib/tauri-dev-mock-resource-profiles";

/** The profile catalog for the GPUI driver, and the check of each one over all namespaces. The mock names a removed CRD by the profile's id. */
export function exportResourceProfiles(clusterContext: string) {
	return {
		catalog: profileCatalog,
		checks: profileCatalog.map(({ id }) => profileCheck(clusterContext, id, [])),
	};
}
