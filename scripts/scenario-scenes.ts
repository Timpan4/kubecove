// Pictures of the shared scenarios from both clients, for a design review.
// Walks the scenarios whose IDs start with a listed prefix (PARITY_PREFIX syntax), offscreen in
// GPUI with real glyphs (rust/gpui/tests/parity/scenes.rs) and in the web parity driver, and
// writes gpui-<scenario>-<step>.png, web-<scenario>-<step>.png and index.json with the pairs.
// Usage: bun scripts/scenario-scenes.ts <prefix,prefix> [output directory]
// PARITY_JOBS sets the GPUI processes and the web pages, each at most 12.
import { copyFile, mkdir, readdir, readFile, rm, writeFile } from "node:fs/promises";
import { availableParallelism } from "node:os";
import { join, resolve } from "node:path";
import { loadContract } from "../e2e/parity/contract";
import { buildParity, spawnGroup } from "../e2e/parity/gpui-run";
import { LOG_TIME_ZONE, usesLocalLogTime } from "../e2e/parity/log-clock";
import { runWeb } from "../e2e/parity/web";
import { holdFrameIsolation } from "./gpui-frame-process";

type GpuiScene = { id: string; status: "passed" | "failed"; failedStep?: number; error?: string; pictures: number[] };
type WebScene = { id: string; status: "passed" | "failed"; error?: string };

const prefixes = (process.argv[2] ?? "").split(",").map((prefix) => prefix.trim()).filter(Boolean);
if (!prefixes.length) throw new Error("Usage: bun scripts/scenario-scenes.ts <prefix,prefix> [output directory]");
const scenarios = (await loadContract()).scenarios.filter(({ id }) => prefixes.some((prefix) => id.startsWith(prefix)));
if (!scenarios.length) throw new Error(`No scenarios start with ${prefixes.join(", ")}`);
const jobs = Math.min(12, scenarios.length, Number(process.env.PARITY_JOBS ?? Math.ceil(availableParallelism() / 2)));
if (!Number.isInteger(jobs) || jobs < 1) throw new Error(`PARITY_JOBS must be a positive integer: ${process.env.PARITY_JOBS}`);

const run = resolve("e2e/artifacts", `scenes-${crypto.randomUUID()}`);
const out = resolve(process.argv[3] ?? join(run, "scenes"));
const raw = { web: join(run, "web"), gpui: join(run, "gpui") };
await Promise.all([raw.web, raw.gpui, out].map((directory) => mkdir(directory, { recursive: true })));

const controller = new AbortController();
const { signal } = controller;
const interrupt = () => controller.abort(new Error("Interrupted"));
process.once("SIGINT", interrupt);
process.once("SIGTERM", interrupt);

async function walkGpui(executable: string, fixture: string): Promise<GpuiScene[]> {
	const env = {
		...process.env,
		KUBECONFIG: undefined,
		KUBECOVE_PARITY_FIXTURE: fixture,
		KUBECOVE_PARITY_SCENARIO_IDS: undefined,
		KUBECOVE_PARITY_SCENARIO_PREFIX: undefined,
		KUBECOVE_SCENES_OUT: raw.gpui,
		KUBECOVE_SCENES_PREFIXES: prefixes.join(","),
		TZ: scenarios.some(usesLocalLogTime) ? LOG_TIME_ZONE : process.env.TZ,
	};
	return (await Promise.all(Array.from({ length: jobs }, async (_, index) => {
		const shard = await spawnGroup([executable, "scenes::scenario_scenes", "--exact", "--nocapture"], { ...env, KUBECOVE_PARITY_SHARD: `${index}/${jobs}` }, signal);
		const log = join(run, `gpui-${index}.log`);
		await writeFile(log, shard.output);
		if (shard.code !== 0) throw new Error(`GPUI scene process ${index} exited ${shard.code}; see ${log}`);
		const scenes: GpuiScene[] = JSON.parse(await readFile(join(raw.gpui, `gpui-scenes-${index}.json`), "utf8"));
		return scenes;
	}))).flat();
}

try {
	const fixture = join(run, "fixture.json");
	const [exported, executable] = await Promise.all([
		spawnGroup([process.execPath, "e2e/parity/visual/export-fixture.ts", fixture], process.env, signal),
		buildParity(resolve("rust/gpui"), { ...process.env, ARGV0: undefined }, run, signal),
	]);
	if (exported.code !== 0) throw new Error(`Fixture export exited ${exported.code}\n${exported.output}`);
	const isolation = await holdFrameIsolation("shared", signal);
	let gpui: GpuiScene[];
	try {
		[gpui] = await Promise.all([walkGpui(executable, fixture), runWeb({ scenarios }, raw.web, signal, jobs)]);
	} finally { if (isolation.state === "held") await isolation.release(); }
	const web: WebScene[] = JSON.parse(await readFile(join(raw.web, "web.json"), "utf8")).scenarios;

	// An earlier walk into the same directory can hold pictures of steps that moved since.
	for (const name of await readdir(out)) if (/^(gpui|web)-.+-\d+\.png$/.test(name)) await rm(join(out, name));
	const webPictures = new Set(await readdir(raw.web));
	const pairs = [];
	for (const [scenarioIndex, scenario] of scenarios.entries()) {
		const scene = gpui.find(({ id }) => id === scenario.id);
		const webScene = web.find(({ id }) => id === scenario.id);
		if (!scene || !webScene) throw new Error(`No ${scene ? "web" : "GPUI"} result for ${scenario.id}`);
		const webFailed = webScene.status === "failed" ? Number(/^step (\d+) /.exec(webScene.error ?? "")?.[1] ?? 0) : undefined;
		for (const [index, step] of scenario.steps.entries()) {
			if (!step.action.startsWith("expect") && index !== scenario.steps.length - 1 && index !== scene.failedStep && index !== webFailed) continue;
			const webSource = `web-${scenarioIndex}-${index === webFailed ? "failure" : index}.png`;
			const pair = {
				scenario: scenario.id,
				title: scenario.title,
				stepIndex: index,
				step,
				gpui: scene.pictures.includes(index) ? `gpui-${scenario.id}-${index}.png` : null,
				web: webPictures.has(webSource) ? `web-${scenario.id}-${index}.png` : null,
				gpuiFailed: index === scene.failedStep,
				webFailed: index === webFailed,
			};
			if (!pair.gpui && !pair.web) continue;
			if (pair.gpui) await copyFile(join(raw.gpui, pair.gpui), join(out, pair.gpui));
			if (pair.web) await copyFile(join(raw.web, webSource), join(out, pair.web));
			pairs.push(pair);
		}
	}
	const failures = [
		...gpui.filter(({ status }) => status === "failed").map(({ id, failedStep, error }) => ({ driver: "gpui", id, failedStep, error })),
		...web.filter(({ status }) => status === "failed").map(({ id, error }) => ({ driver: "web", id, error })),
	];
	await writeFile(join(out, "index.json"), JSON.stringify({ prefixes, failures, pairs }, null, 2));
	for (const failure of failures) console.log(`${failure.driver} stopped early: ${failure.id}: ${failure.error}`);
	console.log(`${scenarios.length} scenarios, ${pairs.filter((pair) => pair.gpui).length} GPUI and ${pairs.filter((pair) => pair.web).length} web pictures, ${pairs.filter((pair) => pair.gpui && pair.web).length} pairs, ${failures.length} early stops: ${join(out, "index.json")}`);
} finally {
	process.removeListener("SIGINT", interrupt);
	process.removeListener("SIGTERM", interrupt);
}
