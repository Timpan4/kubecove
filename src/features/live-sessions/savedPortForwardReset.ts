import type { SavedForwardTargetField } from "./portForwardForms";

export const resetMessages = {
	clusterContext:
		"Service port cleared because the cluster context changed. Enter it again for the Service you choose.",
	namespace: "Service port cleared because the namespace changed. Enter it again for the Service you choose.",
	serviceName: "Service port cleared because the Service changed. Enter it again for the Service you choose.",
} satisfies Record<SavedForwardTargetField, string>;
