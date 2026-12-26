import { exportAccessCapacity } from "./export-access-capacity";
import { exportExternalMetrics } from "./export-external-metrics";
import { exportFleet } from "./export-fleet";
import { exportResourceProfiles } from "./export-resource-profiles";

/** Keys match `Areas` in `rust/gpui/tests/common/areas/mod.rs`. */
export function exportAreas(clusterContext: string) {
	return {
		accessCapacity: exportAccessCapacity(clusterContext),
		externalMetrics: exportExternalMetrics(clusterContext),
		fleet: exportFleet(clusterContext),
		resourceProfiles: exportResourceProfiles(clusterContext),
	};
}
