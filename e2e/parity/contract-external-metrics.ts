import { EXTERNAL_METRICS_STATES } from "../../src/lib/tauri-dev-mock-external-metrics";
import { boolean, count, noPayload, oneOf, string, strings, type StepParsers, withOptional } from "./contract-values";

const METRICS = ["CPU", "CPU throttling", "Memory", "OOM kills", "Restarts"] as const;
const COVERAGE = ["Complete", "Partial", "No data", "Access denied", "Timed out", "Failed"] as const;
const CHECKS = ["Reachable", "Access denied", "Unreachable", "Incompatible"] as const;
const FIELDS = ["Name", "Namespace", "Service", "Port", "Path prefix", "URL", "Username", "Token", "Password", "Cluster labels"] as const;

/** Historical metrics and cost from external providers (ADRs 0052 and 0053). */
export const externalMetricsSteps = {
	/** Scripts the providers and what they answer. */
	configureExternalMetrics: (item) => ({ state: oneOf(EXTERNAL_METRICS_STATES, item.state, "an external metrics state") }),
	/** How many history and cost queries were sent since the last setup. */
	expectExternalMetricsQueries: (item) => ({ count: count(item.count) }),

	/** Opens the closed "Metric history" section of the Details tab. */
	openMetricHistory: noPayload,
	expectMetricHistoryText: (item) => ({ text: string(item.text) }),
	/** One metric. `series` are all its lines in order, as `pod / container: latest value`. */
	expectMetricHistory: (item) => withOptional(
		{ metric: oneOf(METRICS, item.metric, "a metric"), coverage: oneOf(COVERAGE, item.coverage, "a coverage") },
		{
			message: item.message === undefined ? undefined : string(item.message),
			series: item.series === undefined ? undefined : strings(item.series, true),
		},
	),
	chooseMetricRange: (item) => ({ range: oneOf(["1 hour", "6 hours", "24 hours", "7 days"] as const, item.range, "a time range") }),
	/** Focuses the chart and moves this many steps back from the last one. `expectMetricHistory` then shows that step. */
	readMetricSample: (item) => ({ metric: oneOf(METRICS, item.metric, "a metric"), back: count(item.back) }),
	/** The Pods could not be read, so no metric shows. */
	expectMetricHistoryError: (item) => ({ text: string(item.text) }),

	/** From the metric history or the cost view, whichever is open. */
	openMetricsProviders: noPayload,
	closeMetricsProviders: noPayload,
	/** `providers` are all names in order. */
	expectMetricsProviders: (item) => ({ providers: strings(item.providers, true) }),
	expectMetricsProvider: (item) => ({ name: string(item.name), endpoint: string(item.endpoint), managed: boolean(item.managed) }),
	checkMetricsProvider: (item) => ({ name: string(item.name) }),
	expectMetricsProviderCheck: (item) => ({ name: string(item.name), state: oneOf(CHECKS, item.state, "a provider state"), message: string(item.message) }),
	removeMetricsProvider: (item) => ({ name: string(item.name) }),
	addMetricsProvider: noPayload,
	/** Whether the form offers a URL, which a server leaves to its operator. */
	expectMetricsProviderUrlOffered: (item) => ({ offered: boolean(item.offered) }),
	chooseMetricsProviderOption: (item) => ({ field: oneOf(["Type", "Connection", "Scheme", "Sign-in"] as const, item.field, "a provider option"), value: string(item.value) }),
	fillMetricsProviderField: (item) => ({ field: oneOf(FIELDS, item.field, "a provider field"), value: string(item.value) }),
	saveMetricsProvider: noPayload,
	/** All provider names in Settings, External providers. */
	expectSettingsProviders: (item) => ({ providers: strings(item.providers, true) }),

	openCostAllocation: noPayload,
	expectCostText: (item) => ({ text: string(item.text) }),
	/** One row in order: name, CPU, memory, cost and coverage. */
	expectCostRow: (item) => ({ name: string(item.name), cells: strings(item.cells, false) }),
	groupCostBy: (item) => ({ grouping: oneOf(["Namespace", "Workload"] as const, item.grouping, "a cost grouping") }),
	/** Opens the closed "Workload cost" section of the Details tab. */
	openWorkloadCost: noPayload,
	expectWorkloadCostText: (item) => ({ text: string(item.text) }),
	/** All rows of the section, each as its name and then its cells. */
	expectWorkloadCost: (item) => ({ name: string(item.name), cells: strings(item.cells, false) }),
} satisfies StepParsers;
