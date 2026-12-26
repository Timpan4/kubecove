// First usable render, peak memory and selection latency of the grouped topology at 5,000
// workloads, with the grouped counts checked against the resource table. Measurement only.
// Usage: bun scripts/topology-groups-measure.ts [--client web|gpui] [--bin <release frames test binary>] [--out <dir>]
// Build the GPUI binary with `cargo test --release --test frames --no-run` in rust/gpui.
// Writes <client>-<phase>.json for the full scope and again with one denied namespace. Memory
// is Linux only: the web peak is the largest summed PSS of the browser's processes, sampled
// every 50 ms, and the GPUI peak is the process's VmHWM.
import { mkdir, readdir, readFile, writeFile } from "node:fs/promises";
import { join, resolve } from "node:path";
import { chromium, type Page } from "playwright-core";
import { chromeExecutable, freePort, startIdentity, stopGroup, waitFor } from "../.agents/skills/verify-kubecove/scripts/processes";
import { seedWorkspace } from "../e2e/parity/web-shell";
import { SCALE_DENIED_NAMESPACE, SCALE_NAMESPACES, SCALE_WORKLOADS, scaleTopology, scaleWorkload } from "../src/lib/tauri-dev-mock-topology-scale";

const PHASES = ["topology-scale", "topology-scale-denied"] as const;
type Phase = (typeof PHASES)[number];
const NAMESPACE = "tenant-000";
const SELECTED = 3;
const ROUNDS = 5;

const args = process.argv.slice(2);
const option = (name: string, fallback: string) => {
	const index = args.indexOf(name);
	return index === -1 ? fallback : (args[index + 1] ?? fallback);
};
const client = option("--client", "web");
if (client !== "web" && client !== "gpui") throw new Error(`--client must be web or gpui: ${client}`);
const out = resolve(option("--out", join("e2e", "artifacts", "topology-groups")));
await mkdir(out, { recursive: true });

async function children(pid: number): Promise<number[]> {
	const threads = await readdir(`/proc/${pid}/task`).catch(() => []);
	const lists = await Promise.all(threads.map((thread) => readFile(`/proc/${pid}/task/${thread}/children`, "utf8").catch(() => "")));
	const direct = lists.join(" ").split(/\s+/).filter(Boolean).map(Number);
	return [...direct, ...(await Promise.all(direct.map(children))).flat()];
}

/** The browser runs under this process, beside the page server. */
async function browserPssMiB(server: number): Promise<number> {
	const excluded = new Set([server, ...(await children(server))]);
	const pids = (await children(process.pid)).filter((pid) => !excluded.has(pid));
	const rollups = await Promise.all(pids.map((pid) => readFile(`/proc/${pid}/smaps_rollup`, "utf8").catch(() => "")));
	return rollups.reduce((sum, rollup) => sum + Number(/^Pss:\s+(\d+)/m.exec(rollup)?.[1] ?? 0), 0) / 1024;
}

function samplePeak(server: number) {
	let peak = 0;
	let running = true;
	const done = (async () => {
		while (running) {
			peak = Math.max(peak, await browserPssMiB(server));
			await Bun.sleep(50);
		}
	})();
	return async () => { running = false; await done; return peak || null; };
}

const count = (text: string | null) => {
	const number = /^\s*(\d+) /.exec(`${text} `)?.[1];
	if (!number) throw new Error(`No count in ${JSON.stringify(text)}`);
	return Number(number);
};
const summarize = (samples: number[]) => {
	const sorted = samples.toSorted((left, right) => left - right);
	return { median: sorted[Math.floor(sorted.length / 2)], max: sorted.at(-1), samples: sorted.length };
};
function requireEqual(what: string, actual: number, expected: number) {
	if (actual !== expected) throw new Error(`${what}: ${actual}, expected ${expected}`);
}

/** Clicks in the page and resolves two frames after `result` is in the document, so Playwright's own round trips are left out. */
const clickUntil = (page: Page, target: string, result: string) => page.evaluate(async ({ target, result }) => {
	const element = document.querySelector<HTMLElement>(target);
	if (!element) throw new Error(`Missing ${target}`);
	const frame = () => new Promise((resolve) => requestAnimationFrame(resolve));
	const started = performance.now();
	element.click();
	while (!document.querySelector(result)) {
		if (performance.now() - started > 30_000) throw new Error(`Missing ${result}`);
		await frame();
	}
	await frame();
	await frame();
	return performance.now() - started;
}, { target, result });

async function measureWeb(port: number, server: number, phase: Phase) {
	const browser = await chromium.launch({ executablePath: chromeExecutable(), headless: true });
	const stopSampling = process.platform === "linux" ? samplePeak(server) : async () => null;
	try {
		const page = await browser.newPage({ viewport: { width: 1440, height: 900 } });
		page.setDefaultTimeout(30_000);
		await page.addInitScript((value) => sessionStorage.setItem("parity-shell-read", value), phase);
		await page.goto(`http://127.0.0.1:${port}/`);
		await seedWorkspace(page);
		const group = (key: string) => `[data-topology-group="${key}"]`;
		// The workspace is stored now, so a reload is a launch into it.
		const launched = performance.now();
		await page.reload();
		await page.getByRole("button", { name: "Open resources", exact: true }).waitFor();
		const opened = performance.now();
		await page.getByRole("button", { name: "Open resources", exact: true }).click();
		await page.locator(group(NAMESPACE)).waitFor();
		const usable = performance.now();

		const mapNodes = () => page.locator(".svelte-flow__node").count();
		const grouped = await mapNodes();
		const summary = (await page.locator("[data-topology-groups-summary]").innerText()).split("\n")[0];
		const table = page.getByText(/^\d+ resources · page \d+ of \d+$/);
		const denied = phase === "topology-scale-denied";
		const nodes = scaleTopology("mock-dev").nodes;
		const expected = denied ? nodes.filter((node) => node.namespace !== SCALE_DENIED_NAMESPACE).length : nodes.length;
		requireEqual("Grouped objects", count(summary), expected);
		requireEqual("Table rows", count(await table.innerText()), expected);

		// Read before a namespace opens, while the list still shows this row.
		const deniedNotes = denied ? await page.locator(`${group(SCALE_DENIED_NAMESPACE)} [data-group-notes]`).innerText() : null;

		const row = (index: number) => `${NAMESPACE}/Deployment/${scaleWorkload(index * SCALE_NAMESPACES)}`;
		const expandMs = await clickUntil(page, `${group(NAMESPACE)} button`, group(row(0)));
		const selections: number[] = [];
		let branch = 0;
		for (let sample = 0; sample < SELECTED * ROUNDS; sample++) {
			const index = sample % SELECTED;
			const node = `.svelte-flow__node[data-id="mock-dev:apps/v1:Deployment:${NAMESPACE}:${scaleWorkload(index * SCALE_NAMESPACES)}"]`;
			selections.push(await clickUntil(page, `${group(row(index))} button`, node));
			branch = Math.max(branch, await mapNodes());
		}
		await page.screenshot({ path: join(out, `web-${phase}.png`) });

		const objects = count(await page.locator(`${group(NAMESPACE)} [data-group-objects]`).innerText());
		const openTableMs = await clickUntil(page, `${group(NAMESPACE)} button[aria-label$="in table"]`, "[data-table-group]");
		requireEqual("Rows of the opened group", count(await table.innerText()), objects);

		return {
			client: "web", phase, workloads: SCALE_WORKLOADS, objects: expected, summary, deniedNotes,
			firstUsableMs: { fromLaunch: usable - launched, fromOpen: usable - opened },
			expandMs, selectionMs: summarize(selections), openTableMs,
			renderedNodes: { grouped, branch }, memoryMiB: { peak: await stopSampling() },
			browser: browser.version(), build: "development mock bundle, not minified",
		};
	} finally {
		await stopSampling();
		await browser.close();
	}
}

async function runWeb() {
	const port = await freePort();
	const env = { ...process.env };
	Reflect.deleteProperty(env, "KUBECONFIG");
	Reflect.deleteProperty(env, "ARGV0");
	const server = Bun.spawn([process.execPath, "e2e/parity/web-bundle-server.ts", String(port), out], {
		env, detached: true, stdout: Bun.file(join(out, "server.log")), stderr: Bun.file(join(out, "server-errors.log")),
	});
	const identity = startIdentity(server.pid);
	try {
		await waitFor("the web app", async (signal) => (await fetch(`http://127.0.0.1:${port}/`, { signal })).ok);
		for (const phase of PHASES) await save(phase, await measureWeb(port, server.pid, phase));
	} finally {
		if (!(await stopGroup(server.pid, identity))) console.error(`Could not stop the page server ${server.pid}`);
	}
}

async function runGpui() {
	const binary = resolve(option("--bin", ""));
	if (!option("--bin", "") || !(await Bun.file(binary).exists())) throw new Error("--bin must name the built frames test binary");
	const fixture = join(out, "fixture.json");
	await run(["bun", "e2e/parity/visual/export-fixture.ts", fixture], {});
	for (const phase of PHASES) {
		const report = join(out, `gpui-${phase}.json`);
		await run([binary], { KUBECOVE_FRAMES_FIXTURE: fixture, KUBECOVE_TOPOLOGY_GROUPS_REPORT: report, KUBECOVE_TOPOLOGY_GROUPS_PHASE: phase });
		console.log(await readFile(report, "utf8"));
	}
}

async function run(command: string[], env: Record<string, string>) {
	const child = Bun.spawn(command, { env: { ...process.env, ...env }, stdout: "inherit", stderr: "inherit" });
	const code = await child.exited;
	if (code !== 0) throw new Error(`${command[0]} exited ${code}`);
}

async function save<Result extends object>(phase: Phase, result: Result) {
	const text = JSON.stringify(result, null, 2);
	await writeFile(join(out, `web-${phase}.json`), `${text}\n`);
	console.log(text);
}

await (client === "web" ? runWeb() : runGpui());
