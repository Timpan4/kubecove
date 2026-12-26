import { expect } from "@wdio/globals";
import { after, before, describe, it } from "mocha";
import type { CostAllocation } from "../../../src/lib/external-metrics-types";
import type { JsonObject } from "../../../src/lib/types";
import { allocations } from "../../fixtures/providers/server";
import { type LabProvider, providerCalls } from "../../harness/provider-calls";
import { costFixture, costRecording } from "../../harness/provider-cost";
import { providerNamespace, providerServices } from "../../harness/provider-lab";
import { parseFixtures } from "../../harness/provider-options";
import { namespaceObject } from "../../harness/recovery-fixtures";
import { eventually, type Lab, openLab } from "../../harness/recovery-session";

const { namespaces, workload, unpriced, hourlyCost, cpuCores, ramBytes } = costFixture;
const hour = 3600;
const enabled = parseFixtures(process.env.KUBECOVE_E2E_FIXTURES);
const both = [namespaces.first, namespaces.second];

function row(cost: CostAllocation, namespace: string, name?: string) {
	const found = cost.rows.filter((candidate) => candidate.namespace === namespace && candidate.workloadName === name);
	if (found.length !== 1 || !found[0]) throw new Error(`${found.length} rows for ${namespace}/${name ?? ""}`);
	return found[0];
}

// Issue #942, ADR 0053.
describe("workload cost", function () {
	this.timeout(120_000);
	let lab: Lab;
	let calls: ReturnType<typeof providerCalls>;
	before(async () => {
		lab = await openLab();
		calls = providerCalls(lab);
	});
	after(() => lab?.close());

	it("has no provider until one is registered, and gives no cost for one that is absent", async () => {
		expect((await calls.list()).filter(({ kind }) => kind === "openCost")).toEqual([]);
		const absent = await calls.register("Absent", "openCost", { service: "not-installed", port: 9003 });
		// The API server itself answers 404 for a Service that does not exist.
		expect(["unreachable", "incompatible"]).toContain((await absent.check()).state);
		const now = Math.floor(Date.now() / 1000);
		const { coverage, rows, idleCost, message } = await absent.cost({ namespaces: [], grouping: "namespace", start: now - 4 * hour, end: now });
		expect([coverage, rows, idleCost]).toEqual(["failed", [], null]);
		expect(message).toBeTruthy();
	});

	describe("with recorded answers", () => {
		let provider: LabProvider;
		let gapStart: number;
		let gapEnd: number;
		before(async function () {
			if (!enabled.includes("cost")) return this.skip();
			({ gapStart, gapEnd } = await calls.recording());
			await lab.create(both.map(namespaceObject));
			provider = await calls.register("Recorded", "openCost", providerServices.cost);
		});

		it("reads cost and use by workload, and leaves a missing price out", async () => {
			expect((await provider.check()).state).toBe("reachable");
			const cost = await provider.cost({ namespaces: both, grouping: "workload", start: gapEnd, end: gapEnd + 8 * hour });
			// Partial, because one workload has no price.
			expect([cost.coverage, cost.gaps, cost.idleCost]).toEqual(["partial", [], null]);
			expect(cost.message).toBeTruthy();
			const priced = await provider.cost({ namespaces: [namespaces.first], grouping: "workload", start: gapEnd, end: gapEnd + 8 * hour });
			expect([priced.coverage, priced.rows.map(({ namespace }) => namespace)]).toEqual(["complete", [namespaces.first]]);
			// OpenCost reports no currency, so KubeCove must not name one.
			expect(cost.currency).toBeUndefined();
			for (const side of ["first", "second"] as const) {
				const found = row(cost, namespaces[side], workload);
				expect(found.workloadKind?.toLowerCase()).toBe("deployment");
				expect(found.cost).toBeCloseTo(hourlyCost[side] * 8, 3);
				expect(found.cpuCoreHours).toBeCloseTo(cpuCores[side] * 8, 3);
				expect(found.memoryByteHours).toBeCloseTo(ramBytes[side] * 8, -3);
				expect(found.covered).toBeCloseTo(1, 3);
			}
			const { cost: missing, cpuCoreHours } = row(cost, namespaces.second, unpriced);
			expect([missing, cpuCoreHours?.toFixed(1)]).toEqual([null, "0.8"]);
			const whole = await provider.cost({ namespaces: [], grouping: "namespace", start: gapEnd, end: gapEnd + 8 * hour });
			expect(whole.idleCost).toBeCloseTo(hourlyCost.idle * 8, 3);
			// The sum holds a workload without a price, so it has none either.
			expect(row(whole, namespaces.second).cost).toBeNull();
			expect(row(whole, namespaces.first).cost).toBeCloseTo(hourlyCost.first * 8, 3);
		});

		it("names the missing interval and does not fill it in", async () => {
			const cost = await provider.cost({ namespaces: both, grouping: "workload", start: gapStart - 4 * hour, end: gapEnd + 4 * hour });
			expect(cost.coverage).toBe("partial");
			expect([Math.min(...cost.gaps.map(({ start }) => start)), Math.max(...cost.gaps.map(({ end }) => end))]).toEqual([gapStart, gapEnd]);
			expect(cost.gaps.filter(({ message }) => !message)).toEqual([]);
			const found = row(cost, namespaces.first, workload);
			// Eight of ten hours have data.
			expect(found.cost).toBeCloseTo(hourlyCost.first * 8, 3);
			expect(found.covered).toBeCloseTo(0.8, 2);
		});

		it("gives no cost, and not zero, when the whole window is missing", async () => {
			const { coverage, rows, idleCost } = await provider.cost({ namespaces: [], grouping: "namespace", start: gapStart, end: gapEnd });
			expect(coverage).toBe("noData");
			expect([...rows.map(({ cost }) => cost), idleCost].filter((cost) => cost !== null)).toEqual([]);
		});

		it("tells a silent provider and another API apart from missing data", async () => {
			const silent = await calls.register("Silent", "openCost", providerServices.silent);
			const { coverage, rows } = await silent.cost({ namespaces: both, grouping: "namespace", start: gapEnd, end: gapEnd + hour });
			expect([coverage, rows]).toEqual(["timedOut", []]);
			const wrong = await calls.register("Wrong kind", "prometheus", providerServices.cost);
			expect((await wrong.check()).state).toBe("incompatible");
		});
	});

	(enabled.includes("cost-live") ? describe : describe.skip)("with a real OpenCost", function () {
		this.timeout(20 * 60_000);

		it("answers in the recorded shape, and KubeCove reads it", async () => {
			const path = `/api/v1/namespaces/${providerNamespace}/services/${providerServices.costLive.service}:${providerServices.costLive.port}/proxy/allocation/compute`;
			const fields = "namespace,controllerKind,controller";
			type Allocation = JsonObject & { minutes: number | null };
			// The first scrapes have to reach a window that OpenCost computes.
			const operations = async (start: number, end: number) => {
				const { data }: { data: (Record<string, Allocation> | null)[] | null } = JSON.parse(await lab.kubectl(["get", "--raw", `${path}?window=${start},${end}&aggregate=${encodeURIComponent(fields)}`]));
				return Object.entries(data?.[0] ?? {}).find(([key, { minutes }]) => key.startsWith("operations/") && minutes)?.[1];
			};
			const real = await eventually("the real OpenCost to allocate the operations release", () => {
				const now = Math.floor(Date.now() / 60_000) * 60;
				return operations(now - hour, now);
			}, 15 * 60_000, 15_000);
			const now = Math.floor(Date.now() / 1000);
			const { body } = allocations(costRecording(now), new URLSearchParams({ window: "1h", aggregate: fields }), now);
			const recorded = Object.values(("data" in body ? body.data?.[0] : undefined) ?? {})[0];
			if (!recorded) throw new Error("the recording is empty");
			expect(Object.keys(recorded).filter((field) => !(field in real))).toEqual([]);

			const provider = await calls.register("Live", "openCost", providerServices.costLive);
			expect((await provider.check()).state).toBe("reachable");
			const cost = await provider.cost({ namespaces: ["operations"], grouping: "workload", start: now - hour, end: now });
			// KubeCove reads whole hours. A lab that started in this hour has no allocation in the last whole one.
			const end = now - now % hour;
			expect([cost.start, cost.end]).toEqual([end - hour, end]);
			if (!await operations(end - hour, end)) {
				expect([cost.coverage, cost.rows]).toEqual(["noData", []]);
				return;
			}
			expect(["complete", "partial"]).toContain(cost.coverage);
			expect(row(cost, "operations", "operations").cost).toBeGreaterThan(0);
		});
	});
});
