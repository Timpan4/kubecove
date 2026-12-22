// Resident memory of the GPUI client at fixed points of one session, on its real window and GPU
// renderer in a headless cage compositor. Measurement only; Linux.
// Usage: bun scripts/perf-gpui-memory.ts --bin <release binary built with `--features e2e`>
//        [--fixture large|normal] [--settle-ms 2500] [--out <dir>]
// Writes memory.json with PSS (total and by kind of mapping) and private memory in MB from
// /proc/<pid>/smaps at each point.
import { mkdir, readFile, realpath, writeFile } from "node:fs/promises";
import { join, resolve } from "node:path";
import { readinessTimeoutMs, waitFor } from "../.agents/skills/verify-kubecove/scripts/processes";
import { writeSmokeConfig } from "../e2e/harness/browser-run";
import { gpuiDriver } from "../e2e/harness/gpui-automation";
import { MEMORY_FIXTURE_ROWS, type MemoryFixture, startMemoryFixture } from "../e2e/harness/memory-fixture";

function isMemoryFixture<Value>(value: Value): value is Value & MemoryFixture {
	return Object.hasOwn(MEMORY_FIXTURE_ROWS, String(value));
}

const args = process.argv.slice(2);
const option = (name: string, fallback: string) => {
	const index = args.indexOf(name);
	return index === -1 ? fallback : (args[index + 1] ?? fallback);
};
const requested = resolve(option("--bin", ""));
const size = option("--fixture", "large");
if (!isMemoryFixture(size)) throw new Error(`--fixture must name a memory fixture: ${size}`);
if (!(await Bun.file(requested).exists())) throw new Error("--bin must name the built e2e binary");
// smaps names the file itself, not a symlink to it.
const binary = await realpath(requested);
const settleMs = Number(option("--settle-ms", "2500"));
const out = resolve(option("--out", join("e2e", "artifacts", `gpui-memory-${new Date().toISOString().replace(/[:.]/g, "-")}`)));
const data = join(out, "data");
const remote = join(out, "fixture");
await mkdir(data, { recursive: true });
await mkdir(remote, { recursive: true });

interface Mapping { name: string; pssKb: number }
/** PSS per kind of mapping, and memory no other process shares. Anonymous memory without a name is allocator arenas and thread stacks. */
async function memory(pid: number) {
	const mappings: Mapping[] = [];
	let privateKb = 0;
	for (const line of (await readFile(`/proc/${pid}/smaps`, "utf8")).split("\n")) {
		const header = /^[0-9a-f]+-[0-9a-f]+ \S+ \S+ \S+ \d+\s*(.*)$/.exec(line);
		if (header) mappings.push({ name: header[1] ?? "", pssKb: 0 });
		const pss = /^Pss:\s+(\d+) kB$/.exec(line);
		privateKb += Number(/^Private_(?:Clean|Dirty):\s+(\d+) kB$/.exec(line)?.[1] ?? 0);
		const current = mappings.at(-1);
		if (pss && current) current.pssKb += Number(pss[1]);
	}
	const groups = { heap: 0, anonymous: 0, binary: 0, gpuDriver: 0, libraries: 0, other: 0 };
	for (const { name, pssKb } of mappings) {
		if (name === "[heap]") groups.heap += pssKb;
		else if (name === "" || name.startsWith("[anon")) groups.anonymous += pssKb;
		else if (name.startsWith(binary)) groups.binary += pssKb;
		else if (/nvidia|\/dev\/dri|mesa|libGL|vulkan|gallium|radeon|LLVM/.test(name)) groups.gpuDriver += pssKb;
		else if (name.includes(".so")) groups.libraries += pssKb;
		else groups.other += pssKb;
	}
	const status = await readFile(`/proc/${pid}/status`, "utf8");
	const field = (key: string) => Number(new RegExp(`^${key}:\\s+(\\d+)`, "m").exec(status)?.[1] ?? 0);
	return { pssMb: mappings.reduce((sum, mapping) => sum + mapping.pssKb, 0) / 1024, privateMb: privateKb / 1024, peakRssMb: field("VmHWM") / 1024, threads: field("Threads"),
		groupsMb: Object.fromEntries(Object.entries(groups).map(([key, kb]) => [key, Math.round(kb / 102.4) / 10])) };
}

const fixture = await startMemoryFixture(size, remote);
const kubeconfig = await writeSmokeConfig(remote, "memory", fixture);
const stop = new AbortController();
// `exec` keeps the shell's PID, so the printed PID is this run's client.
const app = Bun.spawn(["cage", "--", "sh", "-c", 'wlr-randr --output HEADLESS-1 --custom-mode 1440x900 && echo "client pid $$" && exec "$0"', binary], {
	detached: true, stdout: "pipe", stderr: Bun.file(join(out, "stderr.log")),
	env: { ...process.env, DISPLAY: undefined, WAYLAND_DISPLAY: undefined, WLR_BACKENDS: "headless", WLR_RENDERER: "gles2",
		WLR_RENDER_DRM_DEVICE: process.env.WLR_RENDER_DRM_DEVICE ?? "/dev/dri/renderD128", WLR_LIBINPUT_NO_DEVICES: "1", KUBECONFIG: undefined,
		KUBECOVE_E2E: "1", KUBECOVE_KUBECONFIG: kubeconfig, KUBECOVE_DATA_DIR: data, KUBECOVE_AUTOMATION_PORT: "0" },
});
let printed = "";
const drained = (async () => {
	const decoder = new TextDecoder();
	for await (const chunk of app.stdout) printed += decoder.decode(chunk, { stream: true });
})();
const points: (Awaited<ReturnType<typeof memory>> & { point: string })[] = [];
try {
	const endpointOf = () => /MCP endpoint (http:\/\/127\.0\.0\.1:\d+\/mcp);/.exec(printed)?.[1];
	await waitFor("the client's automation endpoint", async () => {
		if (app.exitCode !== null) throw new Error("The client exited before its automation endpoint was ready");
		return Boolean(endpointOf());
	}, readinessTimeoutMs, { retryErrors: false });
	const endpoint = endpointOf();
	const pid = Number(/^client pid (\d+)$/m.exec(printed)?.[1]);
	if (!endpoint || !pid) throw new Error("The client did not print its endpoint and PID");
	const ui = await gpuiDriver(endpoint, data, stop.signal);
	const sample = async (point: string) => {
		await Bun.sleep(settleMs);
		const reading = { point, ...(await memory(pid)) };
		points.push(reading);
		console.log(`${point.padEnd(22)} pss=${reading.pssMb.toFixed(1)} MB private=${reading.privateMb.toFixed(1)} MB peakRss=${reading.peakRssMb.toFixed(1)} MB threads=${reading.threads} ${JSON.stringify(reading.groupsMb)}`);
	};
	// The last Pod, so its event is the last of a burst.
	const pod = `profile-pod-${fixture.rows - 1}`;
	const row = `resource:Pod:profile:${pod}:memory-admin`;
	await ui.id("workspace-group:memory-admin");
	await sample("launcher");
	await ui.type("Name", "Memory");
	await ui.click("Create workspace");
	await ui.clickId("open-resources");
	await ui.find("resource rows", (el) => el.label?.startsWith("Open resource profile-") === true);
	await sample("resources");
	await ui.clickId("nav:Workloads");
	await sample("workloads");
	await ui.clickId("search");
	await ui.call("type_text", { text: pod });
	await ui.find("searched Pod", (el) => el.path.split("/").at(-1) === row);
	await sample("searched");
	// Before the burst no Pod has restarts, so this filter hides the row until the client applies the last event.
	const shown = async () => (await ui.call("snapshot")).elements.some((el: { path: string }) => el.path.split("/").at(-1) === row);
	await ui.clickId("health:Restart evidence");
	await waitFor("restart filter", async () => !(await shown()), readinessTimeoutMs, { retryErrors: false });
	const { watches, events } = fixture.burst(5);
	if (watches === 0) throw new Error("The client has no open Pod watch to receive the burst");
	await waitFor("the applied burst", shown, readinessTimeoutMs, { retryErrors: false });
	await ui.clickId("health:Restart evidence");
	await sample(`after ${events} event burst`);
	await ui.clickId(row);
	await sample("detail");
	await ui.clickId("show-yaml");
	await sample("yaml");
	await ui.clickId("nav:Workspace Overview");
	await sample("overview");
	const automation = await ui.call("snapshot");
	await writeFile(join(out, "last-snapshot.json"), JSON.stringify(automation));
} finally {
	stop.abort();
	try { process.kill(-app.pid, "SIGTERM"); } catch { app.kill(); }
	await Promise.race([app.exited, Bun.sleep(5000)]);
	// A stopped or stuck process ignores SIGTERM. The group is gone when nothing is left to kill.
	try { process.kill(-app.pid, "SIGKILL"); } catch { /* already exited */ }
	await Promise.all([app.exited, drained]);
	await fixture.stop();
	await writeFile(join(out, "memory.json"), JSON.stringify({ binary, fixture: size, settleMs, points }, null, 1));
	console.log(`memory -> ${out}`);
}
