import { describe, expect, test } from "bun:test";
import type { CostAllocationRow, MetricSeries } from "@/lib/external-metrics-types";
import { costCells, workloadCost } from "./cost";
import { boundTexts, deniedPodRead, formatMetric, metricChart, sampleText } from "./history";
import { emptyProviderForm, parseProviderForm } from "./provider-form";

const series = (values: (number | null)[], extra: Partial<MetricSeries> = {}): MetricSeries => ({
	pod: "api-1", container: "app", points: values.map((value, time) => ({ time, value })), ...extra,
});
const row = (extra: Partial<CostAllocationRow> = {}): CostAllocationRow => ({ namespace: "payments", workloadKind: "Deployment", workloadName: "api", cpuCoreHours: 1, memoryByteHours: 1024 ** 3, cost: 1, covered: 1, ...extra });

describe("metric chart", () => {
	test("breaks the line at a missing sample and draws a real zero", () => {
		const [line] = metricChart({ series: [series([2, 1, null, 0, 1, null, 2])], truncated: false })?.lines ?? [];
		// Three separate lines, and the last sample alone is a dot.
		expect(line?.path.match(/M/g)).toHaveLength(3);
		expect(line?.path).toContain("M300.0 69.0L400.0 36.0");
		expect(line?.path.endsWith("h0.01")).toBe(true);
	});
	test("has nothing to draw without a sample", () => {
		expect(metricChart({ series: [series([null, null])], truncated: false })).toBeNull();
		expect(sampleText(series([null, null]), "cores", null)).toBe("No sample");
	});
	test("draws the request and limit of all Pods only for a single series", () => {
		const bounded = { limit: 4, request: 1 };
		const one = { series: [series([1], bounded)], truncated: false, unit: "cores" as const };
		const chart = metricChart(one);
		expect(chart?.references.map(({ label }) => label)).toEqual(["Request", "Limit"]);
		expect(chart?.max).toBe(4);
		expect(boundTexts(one, chart)).toEqual(["Request, all Pods: 1 cores (dashed line)", "Limit, all Pods: 4 cores (dashed line)"]);
		for (const several of [{ ...one, series: [series([1], bounded), series([2], bounded)] }, { ...one, truncated: true }]) {
			const unbounded = metricChart(several);
			expect(unbounded?.references).toEqual([]);
			expect(unbounded?.max).toBeLessThan(4);
			expect(boundTexts(several, unbounded)).toEqual(["Request, all Pods: 1 cores", "Limit, all Pods: 4 cores"]);
		}
	});
	test("shows nothing for an unknown request or limit", () => {
		const unknown = { series: [series([1], { limit: 4 })], truncated: false, unit: "cores" as const };
		expect(boundTexts(unknown, metricChart(unknown))).toEqual(["Limit, all Pods: 4 cores (dashed line)"]);
		const none = { ...unknown, series: [series([1])] };
		expect(boundTexts(none, metricChart(none))).toEqual([]);
	});
	test("names the read that Kubernetes denied", () => {
		expect(deniedPodRead("Kubernetes denied list replicasets in namespace shop, so no metrics were requested.")).toEqual({ verb: "list", resource: "replicasets", apiGroup: "apps" });
		expect(deniedPodRead("The provider refused the request (403).")).toBeNull();
	});
	test("never rounds use down to zero", () => {
		expect(formatMetric(0.0001, "cores")).toBe("<0.001 cores");
		expect(formatMetric(0.001, "ratio")).toBe("<1%");
		expect(formatMetric(0, "cores")).toBe("0 cores");
	});
});

describe("cost", () => {
	test("tells a missing, a tiny and a zero amount apart", () => {
		expect(costCells(row({ cpuCoreHours: null, cost: null, covered: null }))).toEqual(["Not available", "1 GiB hours", "Not available", "Not available"]);
		expect(costCells(row({ cost: 0.001, covered: 0.999 }), "EUR").slice(2)).toEqual(["<0.01 EUR", "99%"]);
		expect(costCells(row({ cost: 0 }))[2]).toBe("0.00");
	});
	test("finds a Pod's cost through its owners, says whose it is, and never in another namespace", () => {
		const pod = { kind: "Pod", namespace: "payments", name: "api-1-a" };
		const owners = [{ kind: "ReplicaSet", name: "api-1" }, { kind: "Deployment", name: "api" }];
		const rows = [row({ workloadName: "other" }), row({ namespace: "other" }), row()];
		expect(workloadCost({ rows, owners }, pod)).toEqual({ rows: [row()], note: "This is the cost of Deployment api with all its Pods, not of Pod api-1-a alone." });
		expect(workloadCost({ rows }, { ...pod, kind: "Deployment", name: "api" })).toEqual({ rows: [row()] });
		// An owner that is not known is not guessed from the name of the ReplicaSet.
		const unread = workloadCost({ rows, owners: owners.slice(0, 1), ownersMessage: "Owner ReplicaSet api-1: you have no permission." }, pod);
		expect(unread.rows).toEqual([]);
		expect(unread.note).toEndWith("not known, so its cost is not shown. Owner ReplicaSet api-1: you have no permission.");
		expect(workloadCost({ rows: [row({ namespace: "other" })], owners }, pod).rows).toEqual([]);
	});
});

describe("provider form", () => {
	const service = { ...emptyProviderForm(), name: "Lab", namespace: "monitoring", service: "prometheus", port: "9090" };
	test("drops a sign-in that was chosen for a URL when the provider is a Service", () => {
		const { value } = parseProviderForm({ ...service, auth: "bearerToken", secret: "example-token" });
		expect(value?.auth).toBe("none");
		expect(JSON.stringify(value)).not.toContain("example-token");
	});
	test("refuses a credential inside the URL, a wrong port and a wrong label", () => {
		expect(parseProviderForm({ ...service, connection: "url", url: "https://user:pw@example.test" }).error).toContain("Remove the credential");
		expect(parseProviderForm({ ...service, port: "70000" }).error).toContain("port");
		expect(parseProviderForm({ ...service, labels: "cluster" }).error).toContain("name=value");
		expect(parseProviderForm({ ...service, labels: "cluster=dev, region=eu" }).value?.clusterLabels).toEqual({ cluster: "dev", region: "eu" });
	});
});
