import type { FluxAutomationTarget, FluxAutomationTrace } from "./flux-automation-types";
import { kubeconfigArg } from "./tauri-args";
import type { TauriClient } from "./tauri-runtime";

/** Traces a Flux image from its scan to running Pods, or a Receiver or Alert to the objects it names. */
export async function getFluxAutomationTrace(
	client: TauriClient,
	clusterContext: string,
	target: FluxAutomationTarget,
	kubeconfigEnvVar?: string,
): Promise<FluxAutomationTrace> {
	return client.invoke<FluxAutomationTrace>("get_flux_automation_trace", {
		clusterContext,
		target,
		...kubeconfigArg(kubeconfigEnvVar),
	});
}
