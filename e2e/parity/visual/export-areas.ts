import { exportAccessCapacity } from "./export-access-capacity";
import { exportContainerFiles } from "./export-container-files";
import { exportDebugContainers } from "./export-debug-containers";
import { exportExternalMetrics } from "./export-external-metrics";
import { exportFleet } from "./export-fleet";
import { exportGitopsAdmin } from "./export-gitops-admin";
import { exportGitopsDefinitions } from "./export-gitops-definitions";
import { exportHelmOperations } from "./export-helm-operations";
import { exportManifestProjects } from "./export-manifest-projects";
import { exportPlans } from "./export-plans";
import { exportResourceProfiles } from "./export-resource-profiles";

/** Keys match `Areas` in `rust/gpui/tests/common/areas/mod.rs`. */
export function exportAreas(clusterContext: string) {
	return {
		accessCapacity: exportAccessCapacity(clusterContext),
		containerFiles: exportContainerFiles(clusterContext),
		debugContainers: exportDebugContainers(clusterContext),
		externalMetrics: exportExternalMetrics(clusterContext),
		fleet: exportFleet(clusterContext),
		gitopsAdmin: exportGitopsAdmin(clusterContext),
		gitopsDefinitions: exportGitopsDefinitions(clusterContext),
		helmOperations: exportHelmOperations(clusterContext),
		manifestProjects: exportManifestProjects(clusterContext),
		plans: exportPlans(clusterContext),
		resourceProfiles: exportResourceProfiles(clusterContext),
	};
}
