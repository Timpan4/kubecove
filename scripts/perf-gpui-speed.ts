// Action-to-settled latency of the GPUI client on its real NativeBackend, against the loopback
// Kubernetes fixture with an optional per-response delay. Measurement only; Linux or macOS.
// Usage: bun scripts/perf-gpui-speed.ts --bin <release `speed` test binary>
//        [--fixture large|normal] [--latency-ms 0,25] [--out <dir>]
// From rust/gpui/, build with `cargo test --release --features frame-profile --test speed --no-run`.
// Each latency writes
// speed-<ms>.json (the binary's report), requests-<ms>.json (every request the fixture served),
// memory-<ms>.json (the peak resident memory and, on Linux, the resident memory after each action)
// and stderr-<ms>.log (the client's `[kubecove:http]` and `[kubecove:load]` lines).
// MALLOC_* variables are passed on, for a binary built before the harness applied the client's own limits.
// SIGINT and SIGTERM stop the current binary, preserve diagnostics and skip remaining latencies.
import { mkdir, readFile, writeFile } from "node:fs/promises";
import { constants } from "node:os";
import { join, resolve } from "node:path";
import { stringify } from "yaml";
import { MEMORY_FIXTURE_ROWS, type MemoryFixture, startMemoryFixture } from "../e2e/harness/memory-fixture";

function isMemoryFixture<Value>(value: Value): value is Value & MemoryFixture {
	return Object.hasOwn(MEMORY_FIXTURE_ROWS, String(value));
}

const args = process.argv.slice(2);
const option = (name: string, fallback: string) => {
	const index = args.indexOf(name);
	return index === -1 ? fallback : (args[index + 1] ?? fallback);
};
const binary = resolve(option("--bin", ""));
const fixtureOption = option("--fixture", "large");
if (!isMemoryFixture(fixtureOption)) throw new Error(`--fixture must name a memory fixture: ${fixtureOption}`);
const fixtureSize = fixtureOption;
const latencies = option("--latency-ms", "0,25").split(",").map(Number);
const out = resolve(option("--out", join("e2e", "artifacts", `gpui-speed-${new Date().toISOString().replace(/[:.]/g, "-")}`)));
if (!binary || !(await Bun.file(binary).exists())) throw new Error("--bin must name the built speed test binary");

type MemorySample = { epochMs: number; residentMb: number };

/** Samples a process from outside, so any binary can be measured. Other systems have no `/proc`. */
function sampleMemory(pid: number) {
	const samples: MemorySample[] = [];
	const timer = setInterval(async () => {
		const status = await readFile(`/proc/${pid}/status`, "utf8").catch(() => "");
		const residentKb = Number(/^VmRSS:\s+(\d+)/m.exec(status)?.[1]);
		if (residentKb > 0) samples.push({ epochMs: Date.now(), residentMb: residentKb / 1024 });
	}, 50);
	return { samples, stop: () => clearInterval(timer) };
}

type Action = { label: string; startEpochMs: number; endEpochMs: number };

async function measureLatency(latencyMs: number, signal: AbortSignal) {
	const directory = join(out, `fixture-${latencyMs}`);
	const requests = join(out, `requests-${latencyMs}.json`);
	const stderr = join(out, `stderr-${latencyMs}.log`);
	// An isolated HOME keeps the client away from the user's kubeconfig and settings.
	const home = join(directory, "home");
	await mkdir(home, { recursive: true });
	signal.throwIfAborted();
	const fixture = await startMemoryFixture(fixtureSize, directory, { latencyMs });
	const report = join(out, `speed-${latencyMs}.json`);
	// Both servers keep the runner alive, so they stop on every path out of this run.
	let control: ReturnType<typeof Bun.serve> | undefined;
	let memory: ReturnType<typeof sampleMemory> | undefined;
	let peakMb: number | undefined;
	const failures: unknown[] = [];
	try {
		signal.throwIfAborted();
		control = Bun.serve({
			hostname: "127.0.0.1", port: 0,
			fetch(request) {
				const url = new URL(request.url);
				if (url.pathname !== "/burst") return new Response("not found", { status: 404 });
				const events = url.searchParams.get("events");
				return Response.json(fixture.burst(Number(url.searchParams.get("restarts")), events ? Number(events) : undefined));
			},
		});
		const cluster = "kubecove-speed";
		const kubeconfig = join(directory, "kubeconfig");
		await writeFile(kubeconfig, stringify({
			"apiVersion": "v1", "kind": "Config",
			"clusters": [{ name: cluster, cluster: { server: fixture.url, "certificate-authority-data": fixture.authority } }],
			"contexts": ["admin", "restricted"].map((role) => ({ name: `${cluster}-${role}`, context: { cluster, user: `${cluster}-${role}` } })),
			"current-context": `${cluster}-admin`,
			"users": ["admin", "restricted"].map((role) => ({ name: `${cluster}-${role}`, user: { token: "redacted-speed-value" } })),
		}));
		signal.throwIfAborted();
		const child = Bun.spawn([binary], {
			env: {
				PATH: process.env.PATH ?? "",
				HOME: home,
				XDG_CONFIG_HOME: join(home, ".config"),
				XDG_DATA_HOME: join(home, ".local", "share"),
				KUBECONFIG: kubeconfig,
				...Object.fromEntries(Object.entries(process.env).filter(([name]) => name.startsWith("MALLOC_"))),
				KUBECOVE_SPEED_REPORT: report,
				KUBECOVE_SPEED_CONTROL: `127.0.0.1:${control.port}`,
				KUBECOVE_SPEED_CONTEXTS: `${cluster}-admin,${cluster}-restricted`,
				KUBECOVE_SPEED_LATENCY_MS: String(latencyMs),
				KUBECOVE_SPEED_ROWS: String(fixture.rows),
			},
			stdout: "inherit",
			stderr: Bun.file(stderr),
			signal,
			// A stalled binary may never handle a polite signal. Bun signals only this child.
			killSignal: "SIGKILL",
		});
		memory = sampleMemory(child.pid);
		const code = await child.exited;
		// The system records the peak, so it covers the time between the last sample and the exit.
		const peakBytes = child.resourceUsage()?.maxRSS;
		peakMb = peakBytes && peakBytes / 1024 ** 2;
		signal.throwIfAborted();
		if (code !== 0) throw new Error(`speed binary exited ${code}`);
	} catch (cause) {
		failures.push(cause);
	}
	memory?.stop();
	const [controlStop, fixtureStop] = await Promise.allSettled([
		Promise.resolve().then(() => control?.stop(true)),
		Promise.resolve().then(() => fixture.stop()),
	]);
	if (controlStop.status === "rejected") failures.push(new Error("Could not stop the speed control server", { cause: controlStop.reason }));
	if (fixtureStop.status === "rejected") failures.push(new Error("Could not stop the speed fixture server", { cause: fixtureStop.reason }));
	try {
		await writeFile(requests, JSON.stringify(fixture.requests));
	} catch (cause) {
		failures.push(new Error(`Could not write ${requests}`, { cause }));
	}
	if (signal.aborted && !failures.includes(signal.reason)) failures.unshift(signal.reason);
	if (failures.length > 0) {
		throw new AggregateError(failures, `Speed run at ${latencyMs} ms failed. Diagnostics in ${stderr} and ${requests}`);
	}
	const actions: Action[] = (await Bun.file(report).json()).actions;
	// Server-side reads per action, watches included, keyed by method and path without query.
	const perAction = actions.map((action) => {
		const served = fixture.requests.filter((request) => request.epochMs >= action.startEpochMs && request.epochMs <= action.endEpochMs);
		const paths: Record<string, number> = {};
		for (const request of served) {
			const key = `${request.watch ? "WATCH" : request.method} ${request.path.split("?")[0]}`;
			paths[key] = (paths[key] ?? 0) + 1;
		}
		return { label: action.label, served: served.length, watches: served.filter((request) => request.watch).length, paths };
	});
	await writeFile(join(out, `reads-${latencyMs}.json`), JSON.stringify(perAction, null, 1));
	const samples = memory?.samples ?? [];
	const actionMemory = actions.map(({ label, endEpochMs }) => ({ label, residentMb: samples.findLast((sample) => sample.epochMs <= endEpochMs)?.residentMb }));
	await writeFile(join(out, `memory-${latencyMs}.json`), JSON.stringify({ peakMb, actions: actionMemory }, null, 1));
	console.log(`speed latency=${latencyMs}ms -> ${report}`);
}

const cancellation = new AbortController();
function cancel(signal: "SIGINT" | "SIGTERM") {
	if (cancellation.signal.aborted) return;
	process.exitCode = 128 + constants.signals[signal];
	cancellation.abort(new Error(`Speed run cancelled by ${signal}`));
}
const interrupt = () => cancel("SIGINT");
const terminate = () => cancel("SIGTERM");
process.on("SIGINT", interrupt);
process.on("SIGTERM", terminate);
try {
	for (const latencyMs of latencies) {
		cancellation.signal.throwIfAborted();
		await measureLatency(latencyMs, cancellation.signal);
	}
	cancellation.signal.throwIfAborted();
} catch (error) {
	process.exitCode ??= 1;
	// Bun prints the nested failures but omits the aggregate message.
	if (error instanceof AggregateError) console.error(error.message);
	console.error(error);
} finally {
	process.off("SIGINT", interrupt);
	process.off("SIGTERM", terminate);
}
