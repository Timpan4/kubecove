import { mergeActionMaps } from "./action-maps";
import { accessCapacitySteps } from "./contract-access-capacity";
import { containerFilesSteps } from "./contract-container-files";
import { debugContainersSteps } from "./contract-debug-containers";
import { externalMetricsSteps } from "./contract-external-metrics";
import { fleetSteps } from "./contract-fleet";
import { gitopsAdminSteps } from "./contract-gitops-admin";
import { gitopsDefinitionsSteps } from "./contract-gitops-definitions";
import { helmOperationsSteps } from "./contract-helm-operations";
import { manifestProjectsSteps } from "./contract-manifest-projects";
import { navigationAreasSteps } from "./contract-navigation-areas";
import { plansSteps } from "./contract-plans";

export const areaSteps = mergeActionMaps(
	accessCapacitySteps,
	containerFilesSteps,
	debugContainersSteps,
	externalMetricsSteps,
	fleetSteps,
	gitopsAdminSteps,
	gitopsDefinitionsSteps,
	helmOperationsSteps,
	manifestProjectsSteps,
	navigationAreasSteps,
	plansSteps,
);
