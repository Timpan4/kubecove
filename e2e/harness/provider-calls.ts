import type { CostAllocationRequest, ExternalProviderKind, MetricHistoryRequest } from "../../src/lib/external-metrics-types";
import { checkExternalProvider, getCostAllocation, getMetricHistory, listExternalProviders, removeExternalProvider, saveExternalProvider } from "../../src/lib/tauri-external-metrics";
import { providerNamespace, recordingName } from "./provider-lab";
import type { Lab } from "./recovery-session";

type Service = { service: string; port: number };

/** Every call of the `external_metrics` area that the lab specs make. */
export function providerCalls(lab: Lab) {
	/** Registers a Service of the lab for this session, reached through the API server's Service proxy. */
	async function register(name: string, kind: ExternalProviderKind, { service, port }: Service, { context = lab.admin, clusterLabels }: { context?: string; clusterLabels?: Record<string, string> } = {}) {
		const { id } = await saveExternalProvider(lab.client, { name, kind, clusterContext: context, endpoint: { type: "serviceProxy", namespace: providerNamespace, service, port, scheme: "http" }, clusterLabels });
		const provider = { providerId: id, clusterContext: context };
		lab.cleanup(() => removeExternalProvider(lab.client, provider));
		return {
			provider,
			check: () => checkExternalProvider(lab.client, provider),
			history: (request: Pick<MetricHistoryRequest, "target" | "templates" | "window">, clusterContext = context) => getMetricHistory(lab.client, { ...provider, ...request, clusterContext }),
			cost: (request: Pick<CostAllocationRequest, "namespaces" | "grouping" | "start" | "end">) => getCostAllocation(lab.client, { ...provider, ...request }),
		};
	}
	return {
		register,
		list: async (context = lab.admin) => (await listExternalProviders(lab.client, { clusterContext: context })).providers,
		/** What the runner recorded, in seconds since the Unix epoch. */
		async recording() {
			const { data } = await lab.get<{ data: { base: string; gapStart: string; gapEnd: string } }>("configmap", recordingName, providerNamespace);
			return { base: Number(data.base), gapStart: Number(data.gapStart), gapEnd: Number(data.gapEnd) };
		},
	};
}
export type LabProvider = Awaited<ReturnType<ReturnType<typeof providerCalls>["register"]>>;
