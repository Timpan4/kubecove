import { cancellableArg, kubeconfigArg } from "./tauri-args";
import type { TauriClient } from "./tauri-runtime";
import type { CancellableRequest, ResourceSummary } from "./types";
import type { WorkloadDiagnosis } from "./workload-diagnosis-types";

/** Explains a Pending Pod, a controller without its Pods, a failed Job or a CronJob's last runs. */
export async function getWorkloadDiagnosis(
	client: TauriClient,
	{ cluster, kind, name, namespace }: ResourceSummary,
	uid: string | undefined,
	kubeconfigEnvVar?: string,
	cancellable?: CancellableRequest,
): Promise<WorkloadDiagnosis> {
	return client.invoke<WorkloadDiagnosis>("get_workload_diagnosis", {
		clusterContext: cluster,
		kind,
		name,
		namespace: namespace ?? "",
		uid,
		...kubeconfigArg(kubeconfigEnvVar),
		...cancellableArg(cancellable),
	});
}
