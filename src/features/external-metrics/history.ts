import type { MetricCoverage, MetricHistoryResult, MetricPoint, MetricSeries, MetricTemplate, MetricUnit, MetricWindow } from "@/lib/external-metrics-types";

// Text and geometry of the metric history. The GPUI client shows the same text.

export const METRICS = {
	cpuUsage: "CPU",
	cpuThrottling: "CPU throttling",
	memoryWorkingSet: "Memory",
	oomKills: "OOM kills",
	restarts: "Restarts",
} satisfies Record<MetricTemplate, string>;
export const TEMPLATES: MetricTemplate[] = ["cpuUsage", "cpuThrottling", "memoryWorkingSet", "oomKills", "restarts"];

export const COVERAGE = {
	complete: "Complete",
	partial: "Partial",
	noData: "No data",
	denied: "Access denied",
	timedOut: "Timed out",
	failed: "Failed",
} satisfies Record<MetricCoverage, string>;

export const RANGES = {
	"1h": { label: "1 hour", seconds: 3_600, step: 30 },
	"6h": { label: "6 hours", seconds: 21_600, step: 120 },
	"24h": { label: "24 hours", seconds: 86_400, step: 300 },
	"7d": { label: "7 days", seconds: 604_800, step: 1_800 },
} satisfies Record<string, { label: string; seconds: number; step: number }>;
export type MetricRange = keyof typeof RANGES;
export const RANGE_OPTIONS: { value: MetricRange; label: string }[] = (["1h", "6h", "24h", "7d"] as const).map((value) => ({ value, label: RANGES[value].label }));

/** The window that ends now, on whole steps so that a repeated read asks for the same samples. */
export function metricWindow(range: MetricRange, nowMs: number): MetricWindow {
	const { seconds, step } = RANGES[range];
	const end = Math.floor(nowMs / 1000 / step) * step;
	return { start: end - seconds, end, stepSeconds: step };
}

/** Never rounds use down to zero. */
function rounded(value: number, digits: number): string {
	const smallest = 10 ** -digits;
	return value > 0 && value < smallest ? `<${smallest}` : String(Number(value.toFixed(digits)));
}

const MIB = 1024 ** 2;
export function formatMetric(value: number, unit: MetricUnit): string {
	switch (unit) {
		case "cores": return `${rounded(value, value < 0.1 ? 3 : 2)} cores`;
		case "ratio": return `${rounded(value * 100, 0)}%`;
		case "bytes": return value >= 1024 * MIB ? `${rounded(value / (1024 * MIB), 2)} GiB` : `${rounded(value / MIB, 0)} MiB`;
		case "count": return rounded(value, 2);
	}
}

/** The value of one step, or of the last sample when no step is chosen. */
export function sampleText({ points }: MetricSeries, unit: MetricUnit, step: number | null): string {
	const value = step === null ? points.findLast((point) => point.value !== null)?.value : points[step]?.value;
	return value === null || value === undefined ? "No sample" : formatMetric(value, unit);
}

export const seriesName = ({ pod, container }: Pick<MetricSeries, "pod" | "container">) => (container ? `${pod} / ${container}` : pod);

// Five hues, then neutral. A repeated hue would name two containers the same.
const COLORS = ["#338ced", "#e76624", "#00a888", "#d28e05", "#e24d8b"];
/** One color for each container in every chart of the history. */
export function seriesColors(results: readonly MetricHistoryResult[]): Map<string, string> {
	const names = new Set(results.flatMap(({ series }) => series.map(seriesName)));
	return new Map([...names].map((name, index) => [name, COLORS[index] ?? "var(--muted-foreground)"]));
}

export const CHART = { width: 600, height: 72, inset: 3 };

export interface MetricBound {
	label: "Request" | "Limit";
	value: number;
}

/** The sums over all Pods, the same on every series. An absent one is unknown, not zero. */
function bounds([first]: readonly MetricSeries[]): MetricBound[] {
	return ([["Request", first?.request], ["Limit", first?.limit]] as const)
		.flatMap(([label, value]) => (value === undefined ? [] : [{ label, value }]));
}

/** What stands below a chart. `chart` tells whether the values are drawn as lines. */
export function boundTexts({ series, unit }: Pick<MetricHistoryResult, "series" | "unit">, chart: MetricChart | null): string[] {
	const drawn = chart?.references.length ? " (dashed line)" : "";
	return bounds(series).map(({ label, value }) => `${label}, all Pods: ${formatMetric(value, unit)}${drawn}`);
}

export interface MetricChart {
	/** The top of the scale. The bottom is zero. */
	max: number;
	lines: { name: string; path: string }[];
	/** Only for one series. The sum of all Pods beside one container of many would mislead. */
	references: (MetricBound & { y: number })[];
	x: (step: number) => number;
}

/** SVG paths for a window, or null when there is no sample to draw. */
export function metricChart({ series, truncated }: Pick<MetricHistoryResult, "series" | "truncated">): MetricChart | null {
	const samples = series.flatMap(({ points }) => points.flatMap(({ value }) => (value === null ? [] : [value])));
	if (!samples.length) return null;
	const limits = series.length === 1 && !truncated ? bounds(series) : [];
	const peak = [...samples, ...limits.map(({ value }) => value)].reduce((most, value) => Math.max(most, value), 0);
	const max = peak || 1;
	const last = series.reduce((most, { points }) => Math.max(most, points.length - 1), 1);
	const x = (step: number) => (step / last) * CHART.width;
	const y = (value: number) => CHART.height - CHART.inset - (value / max) * (CHART.height - 2 * CHART.inset);
	return {
		max: peak,
		x,
		lines: series.map((item) => ({ name: seriesName(item), path: linePath(item.points, x, y) })),
		references: limits.map((line) => ({ ...line, y: y(line.value) })),
	};
}

/** Starts a new line after each missing sample, so nothing is drawn across a gap. */
export function linePath(points: readonly MetricPoint[], x: (step: number) => number, y: (value: number) => number): string {
	let path = "";
	points.forEach(({ value }, step) => {
		if (value === null) return;
		const previous = points[step - 1]?.value ?? null;
		const next = points[step + 1]?.value ?? null;
		path += `${previous === null ? "M" : "L"}${x(step).toFixed(1)} ${y(value).toFixed(1)}`;
		// A sample between two gaps has no line. A round cap makes it a dot.
		if (previous === null && next === null) path += "h0.01";
	});
	return path;
}

/** The Pods or ReplicaSets that Kubernetes refused to read, from the backend's message. */
export function deniedPodRead(message: string): { verb: string; resource: "pods" | "replicasets"; apiGroup: string } | null {
	const [, verb, resource] = /denied (get|list) (pods|replicasets) in namespace/.exec(message) ?? [];
	if (!verb) return null;
	return resource === "replicasets" ? { verb, resource, apiGroup: "apps" } : { verb, resource: "pods", apiGroup: "" };
}

/** The step that a key moves to, or null for a key that the chart leaves alone. */
export function stepForKey(key: string, current: number | null, last: number): number | null {
	const from = current ?? last;
	const moves = new Map([["ArrowLeft", from - 1], ["ArrowRight", from + 1], ["PageUp", from - 10], ["PageDown", from + 10], ["Home", 0], ["End", last]]);
	const to = moves.get(key);
	return to === undefined ? null : Math.min(last, Math.max(0, to));
}
