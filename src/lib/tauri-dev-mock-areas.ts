/** Mock handlers of the areas that own their whole command group. */
import { accessCapacityHandlers } from "./tauri-dev-mock-access-capacity";
import { containerFilesHandlers } from "./tauri-dev-mock-container-files";
import { debugContainersHandlers } from "./tauri-dev-mock-debug-containers";
import { externalMetricsHandlers } from "./tauri-dev-mock-external-metrics";
import { fleetHandlers } from "./tauri-dev-mock-fleet";
import { gitopsAdminHandlers } from "./tauri-dev-mock-gitops-admin";
import { gitopsDefinitionsHandlers, withDefinitionPlans } from "./tauri-dev-mock-gitops-definitions";
import { helmOperationsHandlers } from "./tauri-dev-mock-helm-operations";
import { manifestProjectsHandlers } from "./tauri-dev-mock-manifest-projects";
import { plansHandlers } from "./tauri-dev-mock-plans";
import { resourceProfilesHandlers } from "./tauri-dev-mock-resource-profiles";

export const areaHandlers = {
	...accessCapacityHandlers,
	...containerFilesHandlers,
	...debugContainersHandlers,
	...externalMetricsHandlers,
	...fleetHandlers,
	...gitopsAdminHandlers,
	...gitopsDefinitionsHandlers,
	...helmOperationsHandlers,
	...manifestProjectsHandlers,
	...plansHandlers,
	...withDefinitionPlans(plansHandlers),
	...resourceProfilesHandlers,
};
