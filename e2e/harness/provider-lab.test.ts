import { describe, expect, test } from "bun:test";
import { gunzipSync } from "node:zlib";
import { parse } from "yaml";
import { allocations, parseWindow } from "../fixtures/providers/server";
import { packChart, repositoryIndex } from "./chart-archive";
import { gitCgi } from "./git-http";
import { observed } from "./gitops-definition-calls";
import { costFixture, costRecording } from "./provider-cost";
import { fixtureServer, livePrometheus, recordedPrometheus } from "./provider-lab";
import { metricFixture, recordedSamples, recordingBase } from "./provider-metrics";
import { excludedSpecs, needsRecoveryLab, parseFixtures } from "./provider-options";
import { validateProviderPins } from "./provider-pins";

const now = 1_800_000_000;
const hour = 3600;

describe("--fixtures", () => {
	test("adds nothing by default, and only what it names", () => {
		const all = ["metric-history", "workload-cost", "helm-release", "gitops-definitions", "gitops-admin"].map((name) => `./specs/real/${name}.e2e.ts`);
		expect(excludedSpecs([], false).sort()).toEqual([...all, "./specs/real/recovery-*.e2e.ts"].sort());
		// --fixtures helm installs Flux, but does not run the recovery specs.
		const enabled = parseFixtures("helm,helm");
		expect([enabled, needsRecoveryLab(enabled), needsRecoveryLab(parseFixtures("metrics,cost"))]).toEqual([["helm"], true, false]);
		expect(excludedSpecs(enabled, false)).not.toContain("./specs/real/helm-release.e2e.ts");
		expect(excludedSpecs(enabled, false)).toHaveLength(all.length);
		expect(() => parseFixtures("metrics,toString")).toThrow("toString");
	});
});

test("the recorded samples have a gap in one namespace and never a zero in it", () => {
	const base = recordingBase(now);
	const { gap, namespaces } = metricFixture;
	const memory = recordedSamples(base).split("\n").filter((line) => line.startsWith("container_memory_working_set_bytes") && line.includes('cluster="lab"') && line.includes('container="app"'));
	const inGap = (namespace: string) => memory.filter((line) => {
		const offset = Number(line.split(" ").at(-1)) - base;
		return line.includes(`namespace="${namespace}"`) && offset >= gap.start && offset < gap.end;
	});
	expect(inGap(namespaces.first)).toEqual([]);
	expect(inGap(namespaces.second)).toHaveLength((gap.end - gap.start) / metricFixture.intervalSeconds);
});

describe("the recorded OpenCost", () => {
	const recording = costRecording(now);
	const ask = (query: Record<string, string>) => allocations(recording, new URLSearchParams(query), now);
	const window = (start: number, end: number) => `${start},${end}`;

	test("leaves a missing interval empty and shortens a partly covered one", () => {
		const { gapStart, gapEnd } = recording;
		const { body } = ask({ window: window(gapStart - hour, gapEnd + hour), step: "1h", aggregate: "namespace" });
		if (!("data" in body)) throw new Error(body.message);
		expect(body.data.map((set) => Object.keys(set).length)).toEqual([2, 0, 0, 2]);
		const day = ask({ window: window(gapEnd - 24 * hour, gapEnd), step: "1d", aggregate: "namespace" }).body;
		if (!("data" in day)) throw new Error(day.message);
		expect(day.data[0]?.[costFixture.namespaces.first]?.minutes).toBe(22 * 60);
		expect(day.data[0]?.[costFixture.namespaces.first]?.totalCost).toBeCloseTo(costFixture.hourlyCost.first * 22, 5);
	});
	test("sends null for a price it does not have, and refuses what it does not record", () => {
		const { body } = ask({ window: "1h", aggregate: "cluster,namespace,controllerKind,controller" });
		if (!("data" in body)) throw new Error(body.message);
		const unpriced = Object.values(body.data[0] ?? {}).find(({ properties }) => "controller" in properties && properties.controller === costFixture.unpriced);
		expect([unpriced?.totalCost, unpriced?.cpuCost]).toEqual([null, null]);
		const refused: Record<string, string>[] = [{ window: "1h", aggregate: "pod" }, { window: "1h", aggregate: "namespace", filter: "namespace:a" }, { window: "soon", aggregate: "namespace" }];
		for (const query of refused) expect(ask(query).status).toBe(400);
		expect([parseWindow("1h30m", now), parseWindow(window(5, 4), now)]).toEqual([[now - 5400, now], undefined]);
	});
});

test("a chart archive depends only on its files, and the index names its digest", async () => {
	const [chart, again, changed] = await Promise.all([packChart("1.0.0"), packChart("1.0.0"), packChart("1.0.0", "note")]);
	expect(again.digest).toBe(chart.digest);
	expect([changed.version, changed.digest === chart.digest]).toEqual([chart.version, false]);
	expect(gunzipSync(chart.archive).toString()).not.toContain("__VERSION__");
	expect(parse(repositoryIndex([chart])).entries[chart.name]).toMatchObject([{ version: "1.0.0", digest: chart.digest, urls: ["lab-app-1.0.0.tgz"] }]);
});

test("every provider object fits the API server and runs a pinned image with limits", async () => {
	expect(validateProviderPins).not.toThrow();
	const objects = [...recordedPrometheus(recordingBase(now)), ...livePrometheus(), ...fixtureServer(await Bun.file("e2e/fixtures/providers/server.ts").text(), now)];
	for (const object of objects) expect(JSON.stringify(object).length).toBeLessThan(1024 * 1024);
	const text = JSON.stringify(objects);
	const images = [...text.matchAll(/"image":"([^"]+)"/g)].map(([, image]) => image);
	expect(images.length).toBeGreaterThan(4);
	expect(images.filter((image) => !/@sha256:[0-9a-f]{64}$/.test(image ?? ""))).toEqual([]);
	expect(text.match(/"limits":/g)).toHaveLength(images.length);
});

test("the Git server asks for a password for one repository only", () => {
	const answer = (path: string) => Bun.spawnSync(["sh", "-c", gitCgi("/bin/false")], { env: { PATH: process.env.PATH, PATH_INFO: path, QUERY_STRING: "", REQUEST_METHOD: "GET" } }).stdout.toString();
	expect(answer("/denied.git/info/refs")).toContain("401");
	expect(answer("/fixtures.git/info/refs")).not.toContain("401");
});

test("a recreated object is a replacement, not a change", () => {
	const was = { kept: { uid: "1", spec: "a" }, edited: { uid: "2", spec: "a" }, gone: { uid: "3", spec: "a" }, recreated: { uid: "4", spec: "a" } };
	const is = { kept: was.kept, edited: { uid: "2", spec: "b" }, recreated: { uid: "5", spec: "a" }, fresh: { uid: "6", spec: "a" } };
	expect(observed(was, is)).toEqual({ edited: "changed", fresh: "added", gone: "removed", kept: "unchanged", recreated: "replaced" });
});
