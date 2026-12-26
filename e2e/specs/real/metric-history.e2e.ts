import { expect } from "@wdio/globals";
import { after, before, describe, it } from "mocha";
import type { MetricHistory, MetricTemplate } from "../../../src/lib/external-metrics-types";
import { type LabProvider, providerCalls } from "../../harness/provider-calls";
import { providerServices } from "../../harness/provider-lab";
import { memoryAt, metricFixture, recordedPods, type RecordedPod, restartsAt } from "../../harness/provider-metrics";
import { namespaceObject, sleepingSet } from "../../harness/recovery-fixtures";
import { type Lab, openLab, refusal } from "../../harness/recovery-session";

const { namespaces, clusters, workload, container, gap, intervalSeconds } = metricFixture;
const minute = 60;
const recorded = (cluster: string, namespace: string) => recordedPods.filter((pod) => pod.cluster === cluster && pod.namespace === namespace);

// Issue #884 section 1, ADR 0052.
describe("metric history", function () {
	this.timeout(180_000);
	let lab: Lab;
	let calls: ReturnType<typeof providerCalls>;
	let own: LabProvider;
	let base: number;
	const target = (namespace: string) => ({ kind: "StatefulSet", namespace, name: workload });
	/** Offsets from the start of the recording. */
	const window = (start: number, end: number) => ({ start: base + start, end: base + end, stepSeconds: intervalSeconds });
	const inCluster = (cluster: string) => ({ clusterLabels: { [metricFixture.clusterLabel]: cluster } });

	before(async () => {
		lab = await openLab();
		calls = providerCalls(lab);
		({ base } = await calls.recording());
		// KubeCove asks Kubernetes for the Pods first. A StatefulSet gives them the recorded names.
		for (const [namespace, replicas] of [[namespaces.first, 2], [namespaces.second, 1]] as const) {
			await lab.create([namespaceObject(namespace), sleepingSet({ name: workload, namespace, container, replicas })]);
			await lab.kubectl(["rollout", "status", `statefulset/${workload}`, "-n", namespace, "--timeout=120s"]);
		}
		own = await calls.register("Recorded", "prometheus", providerServices.prometheus, inCluster(clusters.own));
	});
	after(() => lab?.close());

	function result(history: MetricHistory, template: MetricTemplate) {
		const found = history.results.find((candidate) => candidate.template === template);
		if (!found) throw new Error(`the history has no ${template}`);
		return found;
	}
	/** One series for each recorded container, and each sample equal to what was written. */
	function expectSamples(history: MetricHistory, template: MetricTemplate, pods: RecordedPod[], expected: (pod: RecordedPod, offset: number) => number) {
		const { series, coverage, truncated } = result(history, template);
		expect([coverage, truncated]).toEqual(["complete", false]);
		expect(series.map(({ pod, container: name }) => `${pod}/${name ?? ""}`).sort()).toEqual(pods.map(({ pod }) => `${pod}/${container}`).sort());
		for (const { pod: name, points } of series) {
			const pod = pods.find((candidate) => candidate.pod === name);
			if (!pod) throw new Error(`unexpected Pod ${name}`);
			expect(points.length).toBeGreaterThan(1);
			for (const { time, value } of points) {
				// Between two samples Prometheus repeats the last one.
				const wanted = expected(pod, Math.floor((time - base) / intervalSeconds) * intervalSeconds);
				if (value === null || Math.abs(value - wanted) > wanted * 0.01) throw new Error(`${template} of ${name} at ${time - base}s is ${value}, not ${wanted}`);
			}
		}
	}

	it("reads back the recorded samples, once for each container", async () => {
		expect((await own.check()).state).toBe("reachable");
		const pods = recorded(clusters.own, namespaces.first);
		const steady = await own.history({ target: target(namespaces.first), templates: ["cpuUsage", "cpuThrottling", "memoryWorkingSet"], window: window(10 * minute, 80 * minute) });
		expect([...steady.pods].sort()).toEqual(pods.map(({ pod }) => pod));
		expectSamples(steady, "cpuUsage", pods, ({ cores }) => cores);
		expectSamples(steady, "cpuThrottling", pods, ({ throttled }) => throttled);
		expectSamples(steady, "memoryWorkingSet", pods, memoryAt);
		const restarting = await own.history({ target: target(namespaces.first), templates: ["restarts", "oomKills"], window: window(180 * minute, 220 * minute) });
		expectSamples(restarting, "restarts", pods, restartsAt);
		expectSamples(restarting, "oomKills", pods, (pod, offset) => Math.min(1, restartsAt(pod, offset)));
	});

	it("shows a gap as missing samples and never as zero", async () => {
		const range = { templates: ["cpuUsage", "memoryWorkingSet"] satisfies MetricTemplate[], window: window(gap.start - 30 * minute, gap.end + 30 * minute) };
		const history = await own.history({ target: target(namespaces.first), ...range });
		for (const template of range.templates) {
			const { coverage, message, series } = result(history, template);
			expect(coverage).toBe("partial");
			expect(message).toBeTruthy();
			expect(series).toHaveLength(2);
			for (const { points } of series) {
				// Prometheus repeats a sample for five minutes, and a rate needs two new ones.
				const inside = points.filter(({ time }) => time - base >= gap.start + 10 * minute && time - base < gap.end);
				const outside = points.filter(({ time }) => time - base < gap.start || time - base >= gap.end + 10 * minute);
				expect(inside.length).toBeGreaterThan(40);
				expect(inside.filter(({ value }) => value !== null)).toEqual([]);
				expect(outside.length).toBeGreaterThan(40);
				expect(outside.filter(({ value }) => !value)).toEqual([]);
			}
		}
		// The gap belongs to the other namespace.
		const complete = await own.history({ target: target(namespaces.second), ...range });
		expectSamples(complete, "memoryWorkingSet", recorded(clusters.own, namespaces.second), memoryAt);
	});

	it("says that there is no data before the first sample", async () => {
		const { coverage, series } = result(await own.history({ target: target(namespaces.first), templates: ["cpuUsage"], window: window(-180 * minute, -120 * minute) }), "cpuUsage");
		expect(coverage).toBe("noData");
		expect(series.flatMap(({ points }) => points).filter(({ value }) => value !== null)).toEqual([]);
	});

	it("keeps clusters and namespaces with the same names apart", async () => {
		const other = await calls.register("Elsewhere", "prometheus", providerServices.prometheus, inCluster(clusters.other));
		const range = { templates: ["cpuUsage", "memoryWorkingSet"] satisfies MetricTemplate[], window: window(10 * minute, 40 * minute) };
		const second = await own.history({ target: target(namespaces.second), ...range });
		expectSamples(second, "cpuUsage", recorded(clusters.own, namespaces.second), ({ cores }) => cores);
		const elsewhere = result(await other.history({ target: target(namespaces.first), ...range }), "cpuUsage");
		// This cluster runs history-1 as well, and the other one never recorded it.
		expect(elsewhere.series.filter(({ points }) => points.some(({ value }) => value !== null)).map(({ pod, points }) => [pod, points[0]?.value?.toFixed(2)])).toEqual([["history-0", "2.00"]]);
		// A provider belongs to the context it was registered for.
		await refusal(own.history({ target: target(namespaces.first), ...range }, lab.restricted));
	});

	it("reports a provider that never answers as timed out, beside one that does", async () => {
		const silent = await calls.register("Silent", "prometheus", providerServices.silent);
		const request = { target: target(namespaces.first), templates: ["cpuUsage"] satisfies MetricTemplate[], window: window(10 * minute, 40 * minute) };
		const [hanging, working] = await Promise.all([silent.history(request), own.history(request)]);
		const { coverage, series, message } = result(hanging, "cpuUsage");
		expect(coverage).toBe("timedOut");
		expect(message).toBeTruthy();
		expect(series).toEqual([]);
		expect(result(working, "cpuUsage").coverage).toBe("complete");
	});

	it("needs the Service proxy permission of the user, not of the provider", async () => {
		const denied = await calls.register("Denied", "prometheus", providerServices.prometheus, { context: lab.restricted, ...inCluster(clusters.own) });
		expect((await denied.check()).state).toBe("denied");
		const { coverage, series } = result(await denied.history({ target: target(namespaces.first), templates: ["cpuUsage"], window: window(10 * minute, 40 * minute) }), "cpuUsage");
		expect([coverage, series.length]).toEqual(["denied", 0]);
	});
});
