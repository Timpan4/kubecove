import { mergeActionMaps } from "./action-maps";
import { accessCapacityActions } from "./web-access-capacity";
import { containerFilesActions } from "./web-container-files";
import { debugContainersActions } from "./web-debug-containers";
import { externalMetricsActions } from "./web-external-metrics";
import { fleetActions } from "./web-fleet";
import { gitopsAdminActions } from "./web-gitops-admin";
import { gitopsDefinitionsActions } from "./web-gitops-definitions";
import { helmOperationsActions } from "./web-helm-operations";
import { manifestProjectsActions } from "./web-manifest-projects";
import { navigationAreasActions } from "./web-navigation-areas";
import { plansActions } from "./web-plans";

export const areaActions = mergeActionMaps(
	accessCapacityActions,
	containerFilesActions,
	debugContainersActions,
	externalMetricsActions,
	fleetActions,
	gitopsAdminActions,
	gitopsDefinitionsActions,
	helmOperationsActions,
	manifestProjectsActions,
	navigationAreasActions,
	plansActions,
);
