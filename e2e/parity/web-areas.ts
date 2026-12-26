import { mergeActionMaps } from "./action-maps";
import { accessCapacityActions } from "./web-access-capacity";
import { externalMetricsActions } from "./web-external-metrics";
import { fleetActions } from "./web-fleet";
import { navigationAreasActions } from "./web-navigation-areas";

export const areaActions = mergeActionMaps(
	accessCapacityActions,
	externalMetricsActions,
	fleetActions,
	navigationAreasActions,
);
