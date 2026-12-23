import type { TauriClient } from "./tauri";
import { cancellableArg, kubeconfigArg } from "./tauri-args";
import type { RolloutDiagnosis } from "./rollout-types";
import type { CancellableRequest } from "./types";

/** Explains the rollout behind a Deployment or one of its Pods. */
export async function getRolloutDiagnosis(
	client: TauriClient,
	target: { cluster: string; kind: string; name: string; namespace: string; uid?: string },
	kubeconfigEnvVar?: string,
	cancellable?: CancellableRequest,
): Promise<RolloutDiagnosis> {
	return client.invoke<RolloutDiagnosis>("get_rollout_diagnosis", {
		clusterContext: target.cluster,
		kind: target.kind,
		name: target.name,
		namespace: target.namespace,
		uid: target.uid,
		...kubeconfigArg(kubeconfigEnvVar),
		...cancellableArg(cancellable),
	});
}
