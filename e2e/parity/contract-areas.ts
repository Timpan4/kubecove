import { mergeActionMaps } from "./action-maps";
import { accessCapacitySteps } from "./contract-access-capacity";
import { containerFilesSteps } from "./contract-container-files";
import { debugContainersSteps } from "./contract-debug-containers";
import { externalMetricsSteps } from "./contract-external-metrics";
import { fleetSteps } from "./contract-fleet";
import { manifestProjectsSteps } from "./contract-manifest-projects";
import { navigationAreasSteps } from "./contract-navigation-areas";
import { plansSteps } from "./contract-plans";

export const areaSteps = mergeActionMaps(
	accessCapacitySteps,
	containerFilesSteps,
	debugContainersSteps,
	externalMetricsSteps,
	fleetSteps,
	manifestProjectsSteps,
	navigationAreasSteps,
	plansSteps,
);
