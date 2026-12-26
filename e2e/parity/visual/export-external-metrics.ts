import { costWindow } from "../../../src/features/external-metrics/cost";
import { metricWindow, type MetricRange, TEMPLATES } from "../../../src/features/external-metrics/history";
import type { CostAllocation, CostAllocationRequest, ExternalProviderCheck, ExternalProviderList, MetricHistory, MetricHistoryRequest } from "../../../src/lib/external-metrics-types";
import { isAppError } from "../../../src/lib/tauri";
import {
	checkExternalProviderMock,
	configureExternalMetrics,
	costAllocationMock,
	EXTERNAL_METRICS_STATES,
	type ExternalMetricsMockState,
	externalProvidersMock,
	metricHistoryMock,
} from "../../../src/lib/tauri-dev-mock-external-metrics";
import type { AppError } from "../../../src/lib/types";

type Answer<T> = { value: T } | { error: AppError };

interface StateAnswers {
	state: ExternalMetricsMockState;
	list: ExternalProviderList;
	/** By provider kind, so that a provider added during a scenario has an answer too. */
	checks: { kind: string; check: ExternalProviderCheck }[];
	/** Match on the length of the window and shift the times: the clients ask for a window that ends now. */
	histories: { request: MetricHistoryRequest; answer: Answer<MetricHistory> }[];
	costs: { request: CostAllocationRequest; answer: Answer<CostAllocation> }[];
}

/** A fixed end, so that every export is the same. */
const NOW = Date.UTC(2026, 0, 15, 12);
const PAYMENTS_API = { kind: "Deployment", namespace: "payments", name: "payments-api" };
const PAYMENTS_POD = { kind: "Pod", namespace: "payments", name: "payments-api-7d9c9b7f8d-x4m8v" };

function answer<T>(read: () => T): Answer<T> {
	try {
		return { value: read() };
	} catch (error) {
		if (!isAppError(error)) throw error;
		return { error };
	}
}

function answersIn(state: ExternalMetricsMockState, clusterContext: string): StateAnswers {
	configureExternalMetrics(state, clusterContext);
	const list = externalProvidersMock(clusterContext);
	const ranges: MetricRange[] = state === "complete" ? ["6h", "1h"] : ["6h"];
	const answers: StateAnswers = { state, list, checks: [], histories: [], costs: [] };
	for (const { id: providerId, kind } of list.providers) {
		answers.checks.push({ kind, check: checkExternalProviderMock({ providerId, clusterContext }) });
		if (kind === "prometheus") {
			const reads = ranges.map((range) => ({ range, target: PAYMENTS_API }));
			// One series, so its request and limit are drawn.
			if (state === "complete") reads.push({ range: "6h", target: PAYMENTS_POD }, { range: "6h", target: { kind: "StatefulSet", namespace: "tenant-ledger", name: "ledger" } });
			for (const { range, target } of reads) {
				const request: MetricHistoryRequest = {
					providerId, clusterContext, templates: TEMPLATES, window: metricWindow(range, NOW), target,
				};
				answers.histories.push({ request, answer: answer(() => metricHistoryMock(request)) });
			}
			continue;
		}
		for (const scope of [
			{ grouping: "namespace", namespaces: [] },
			{ grouping: "workload", namespaces: [] },
			{ grouping: "workload", namespaces: ["payments"] },
			{ grouping: "workload", namespaces: ["payments"], workload: PAYMENTS_API },
			{ grouping: "workload", namespaces: ["payments"], workload: PAYMENTS_POD },
		] satisfies Pick<CostAllocationRequest, "grouping" | "namespaces" | "workload">[]) {
			const request: CostAllocationRequest = { providerId, clusterContext, ...scope, ...costWindow("24h", NOW) };
			answers.costs.push({ request, answer: answer(() => costAllocationMock(request)) });
		}
	}
	return answers;
}

/** Fixture for the GPUI driver. Historical metrics and cost from external providers (ADRs 0052 and 0053). */
export function exportExternalMetrics(clusterContext: string) {
	try {
		return { states: EXTERNAL_METRICS_STATES.map((state) => answersIn(state, clusterContext)) };
	} finally {
		configureExternalMetrics("none");
	}
}
