import type { DeliveryObjectRef } from "./delivery-types";
import type { RecoveryReport, RecoveryRequest, RecoverySnapshot, RecoveryTarget } from "./recovery-types";
import { cancellableArg, kubeconfigArg } from "./tauri-args";
import type { TauriClient } from "./tauri-runtime";
import type { CancellableRequest } from "./types";

/** Records the controller and its workloads before a reviewed operation is submitted. */
export async function getRecoverySnapshot(
	client: TauriClient,
	clusterContext: string,
	target: RecoveryTarget,
	workload?: DeliveryObjectRef,
	kubeconfigEnvVar?: string,
	cancellable?: CancellableRequest,
): Promise<RecoverySnapshot> {
	return client.invoke<RecoverySnapshot>("get_recovery_snapshot", {
		clusterContext,
		target,
		workload,
		...kubeconfigArg(kubeconfigEnvVar),
		...cancellableArg(cancellable),
	});
}

/** Compares the live controller and workloads with the snapshot. It never submits anything. */
export async function getRecoveryReport(
	client: TauriClient,
	clusterContext: string,
	request: RecoveryRequest,
	kubeconfigEnvVar?: string,
	cancellable?: CancellableRequest,
): Promise<RecoveryReport> {
	return client.invoke<RecoveryReport>("get_recovery_report", {
		clusterContext,
		request,
		...kubeconfigArg(kubeconfigEnvVar),
		...cancellableArg(cancellable),
	});
}
