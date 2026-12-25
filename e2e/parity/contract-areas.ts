import { mergeActionMaps } from "./action-maps";
import { accessCapacitySteps } from "./contract-access-capacity";
import { externalMetricsSteps } from "./contract-external-metrics";
import { fleetSteps } from "./contract-fleet";
import { navigationAreasSteps } from "./contract-navigation-areas";

export const areaSteps = mergeActionMaps(
	accessCapacitySteps,
	externalMetricsSteps,
	fleetSteps,
	navigationAreasSteps,
);
