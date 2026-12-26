import { spawn } from "node:child_process";
import { request as httpRequest } from "node:http";
import { setTimeout as sleep } from "node:timers/promises";
import type { DeliveryObjectRef } from "../../src/lib/delivery-types";
import { messageFromError } from "../../src/lib/error-redaction";
import type { RecoveryReport, RecoveryRequest, RecoveryTarget } from "../../src/lib/recovery-types";
import { getRecoveryReport } from "../../src/lib/tauri-recovery";
import { createChannel } from "../../src/lib/stream-channel";
import type { TauriClient } from "../../src/lib/tauri-runtime";
import type { JsonObject, JsonValue } from "../../src/lib/types";
import { runnerServer } from "./browser-session";
import { type DropPoint, startDroppingProxy } from "./dropping-proxy";
import { commitScript, type GitEdit } from "./git-edit";
import { assertOwnedObject, deleteArgs, type LabObject, type LabRef, markOwned, ownerValue } from "./lab-owner";
import { type LiveDeployment, type LivePod, newPodsReady, staysFinal } from "./recovery-proof";
import { channelMarker, serverClient } from "./server-session";

/** Polls until `read` returns a value other than undefined. The last error or state goes into the timeout. */
export async function eventually<T>(what: string, read: () => Promise<T | undefined>, timeoutMs = 60_000, intervalMs = 1_000): Promise<T> {
	const deadline = Date.now() + timeoutMs;
	let last = "";
	do {
		try {
			const value = await read();
			if (value !== undefined) return value;
		} catch (error) { last = `: ${String(error)}`; }
		await sleep(intervalMs);
	} while (Date.now() < deadline);
	throw new Error(`timed out waiting for ${what}${last}`);
}

/** Repeats `check` for the whole period, so something that happens late still fails the spec. */
export async function throughout(periodMs: number, check: () => Promise<void>, intervalMs = 1_000) {
	const end = Date.now() + periodMs;
	do { await check(); await sleep(intervalMs); } while (Date.now() < end);
}

export class CommandFailure extends Error {
	constructor(command: string, readonly status: number, detail: string) { super(`${command} failed (${status}): ${detail}`); }
}

/** The error a refused call ended with. Fails when the call was accepted. */
export async function refusal(call: Promise<unknown>): Promise<string> {
	try { await call; } catch (error) {
		if (error instanceof CommandFailure) return error.message;
		throw error;
	}
	throw new Error("the command was accepted");
}

const labs = {
	recovery: {
		ready: () => Boolean(process.env.KUBECOVE_E2E_RECOVERY_LAB || process.env.KUBECOVE_E2E_FIXTURES),
		command: "bun run e2e:real -- --recovery-lab, or --fixtures for a provider spec",
	},
	nodes: { ready: () => process.env.KUBECOVE_E2E_LAB === "nodes", command: "bun run e2e:nodes" },
};

export async function openLab(kind: keyof typeof labs = "recovery") {
	const kubectlPath = process.env.KUBECOVE_E2E_KUBECTL;
	const kubeconfig = process.env.KUBECONFIG;
	if (!kubectlPath || !kubeconfig || !labs[kind].ready()) throw new Error(`run this spec with: ${labs[kind].command}`);
	const owner = ownerValue(process.env.KUBECOVE_E2E_CLUSTER ?? "");
	const { client: server, origin, token } = await runnerServer();
	const kubectlBinary = kubectlPath;
	const cleanups: (() => Promise<void>)[] = [];

	type Transport = ReturnType<typeof serverClient>;
	type Session = Awaited<ReturnType<Transport["login"]>>["session"];
	type Listeners = Map<number, (message: JsonValue) => void>;
	let lastChannel = 0;
	const through = (transport: Transport, session: Session, listeners?: Listeners): TauriClient => ({
		async invoke<T, Args extends object = object>(command: string, args?: Args): Promise<T> {
			const response = await transport.invoke(session, command, args ?? {});
			if (response.ok) return response.json();
			throw new CommandFailure(command, response.status, messageFromError(await response.json().catch(() => null)));
		},
		createChannel: listeners && (<T,>(onMessage: (message: T) => void) => {
			const id = ++lastChannel;
			// SAFETY: the command that gets this channel decides its message type, as in the browser client.
			listeners.set(id, (message) => onMessage(message as T));
			// The server reads a channel argument as its marker.
			return Object.assign(createChannel(id, onMessage, () => { listeners.delete(id); }), { toJSON: () => channelMarker(id) });
		}),
	});
	const byteHeaders = ({ resumeToken }: Session) => ({ "Content-Type": "application/octet-stream", Origin: origin, Authorization: `Bearer ${token}`, "X-Kubecove-Session": resumeToken });
	/** One signed-in client, as a browser tab or a desktop window is. */
	async function openSession() {
		const { session } = await server.login();
		// Only an open socket keeps a session alive, and both clients hold one. Requests alone let it expire.
		const listeners: Listeners = new Map();
		const connect = () => server.connect(session, ({ type, channelId, message }) => { if (type === "channel" && channelId !== undefined && message) listeners.get(channelId)?.(message); });
		let socket = await connect();
		return {
			session,
			client: through(server, session, listeners),
			/** The byte routes, which are not commands. */
			async stream(path: string, { body, signal }: { body?: Blob; signal?: AbortSignal } = {}) {
				const response = await fetch(`${origin}${path}`, { method: "POST", headers: byteHeaders(session), body, signal });
				if (response.ok) return response;
				throw new CommandFailure(path, response.status, messageFromError(await response.json().catch(() => null)));
			},
			/** Sends the first `sent` bytes and then waits, so a spec can break the copy in the middle. */
			stalledUpload(path: string, body: Buffer, sent: number) {
				const request = httpRequest(`${origin}${path}`, { method: "POST", headers: { ...byteHeaders(session), "Content-Length": body.length } });
				// The spec breaks this connection on purpose and reads the outcome from the server.
				request.on("error", () => {});
				request.on("response", (response) => response.resume());
				request.write(body.subarray(0, sent));
				return () => { request.destroy(); };
			},
			disconnect: () => socket.close(),
			/** Resumes the same backend session, as a client does after a network loss. */
			async reconnect() {
				await server.login(session.resumeToken);
				socket = await connect();
			},
			async end() {
				const closed = await server.post("/api/v1/session/close", {}, { Authorization: `Bearer ${token}`, "X-Kubecove-Session": session.resumeToken });
				if (!closed.ok) throw new Error(`the session did not close (${closed.status})`);
			},
		};
	}
	const own = await openSession();
	const { client, session } = own;

	function kubectl(args: string[], input?: string): Promise<string> {
		return new Promise((resolve, reject) => {
			const child = spawn(kubectlBinary, args, { env: { ...process.env, KUBECONFIG: kubeconfig }, stdio: ["pipe", "pipe", "pipe"] });
			let stdout = "";
			let stderr = "";
			child.stdout.on("data", (chunk) => { stdout += chunk; });
			child.stderr.on("data", (chunk) => { stderr += chunk; });
			child.on("error", reject);
			child.on("close", (code) => code === 0 ? resolve(stdout.trim()) : reject(new Error(`kubectl ${args.slice(0, 3).join(" ")} failed (${code}): ${stderr.trim().slice(0, 500)}`)));
			child.stdin.end(input);
		});
	}
	async function get<T>(kind: string, name: string, namespace?: string): Promise<T> {
		return JSON.parse(await kubectl(["get", kind, name, ...(namespace ? ["-n", namespace] : []), "-o", "json"]));
	}
	async function list<T>(kind: string, namespace: string, ...selectors: string[]): Promise<T[]> {
		return JSON.parse(await kubectl(["get", kind, "-n", namespace, "-o", "json", ...selectors])).items;
	}
	const merge = (kind: string, name: string, namespace: string | undefined, patch: JsonObject) =>
		kubectl(["patch", kind, name, ...(namespace ? ["-n", namespace] : []), "--type=merge", "-p", JSON.stringify(patch)]);

	/** Deletes one object only when it still carries this run's marker. */
	async function remove(ref: LabRef) {
		const found = await kubectl(["get", ref.kind, ref.name, ...(ref.namespace ? ["-n", ref.namespace] : []), "--ignore-not-found", "-o", "json"]);
		if (!found) return;
		assertOwnedObject(JSON.parse(found), owner);
		await kubectl(deleteArgs(ref));
	}
	/** Creates marked objects and registers their removal, last created first. */
	async function create(objects: LabObject[]) {
		for (const object of objects) {
			// Register first, so an apply that fails halfway is still cleaned up.
			cleanups.push(() => remove({ kind: resourceArgument(object), name: object.metadata.name, namespace: object.metadata.namespace }));
			await kubectl(["create", "-f", "-"], JSON.stringify(markOwned(object, owner)));
		}
	}
	const commit = (edit: GitEdit) => kubectl(["exec", "-i", "-n", "e2e-system", "deployment/git-server", "-c", "editor", "--", "sh", "-s"], commitScript(edit));

	/** Opens a tunnel to a Service of the lab, and returns its loopback port. */
	function forward({ service, port }: { service: string; port: number }, namespace: string): Promise<number> {
		const child = spawn(kubectlBinary, ["port-forward", `service/${service}`, `:${port}`, "-n", namespace, "--address=127.0.0.1"], { env: { ...process.env, KUBECONFIG: kubeconfig }, stdio: ["ignore", "pipe", "pipe"] });
		const closed = new Promise<void>((resolve) => { child.once("close", () => resolve()); });
		cleanups.push(async () => { child.kill(); await closed; });
		return new Promise((resolve, reject) => {
			let output = "";
			const read = (chunk: Buffer) => {
				output += chunk;
				const local = /Forwarding from 127\.0\.0\.1:(\d+)/.exec(output)?.[1];
				if (local) resolve(Number(local));
			};
			child.stdout.on("data", read);
			child.stderr.on("data", read);
			child.once("error", reject);
			child.once("close", (code) => reject(new Error(`the tunnel to ${service} ended (${code}): ${output.trim().slice(0, 300)}`)));
		});
	}

	/** Stops a controller and registers its restart, so a failing spec cannot leave the lab without it. */
	async function stopController(workload: string, namespace: string, selector: string) {
		const start = async () => {
			await kubectl(["scale", workload, "-n", namespace, "--replicas=1"]);
			await kubectl(["rollout", "status", workload, "-n", namespace, "--timeout=120s"]);
		};
		cleanups.push(start);
		await kubectl(["scale", workload, "-n", namespace, "--replicas=0"]);
		await kubectl(["wait", "--for=delete", "pod", "-n", namespace, "-l", selector, "--timeout=60s"]);
		return start;
	}

	async function workload(name: string, namespace: string) {
		const [deployment, pods] = await Promise.all([get<LiveDeployment & LabObject>("deployment", name, namespace), list<LivePod>("pods", namespace, "-l", `app.kubernetes.io/name=${name}`)]);
		return { deployment, pods, ready: (previous: readonly string[]) => newPodsReady(deployment, pods, previous) };
	}

	/**
	 * Polls the report until `done`, and fails early once it stays at another final verdict. A report that
	 * claims recovery must agree with a kubectl read made right after it, so an early or invented success
	 * fails here whatever the spec waits for. `samePods` is for an operation that delivers what already runs.
	 */
	async function observe(context: string, request: RecoveryRequest, done: (report: RecoveryReport) => boolean, { timeoutMs = 120_000, samePods = false } = {}) {
		const reports: RecoveryReport[] = [];
		const previous = samePods ? [] : request.snapshot.workloads.flatMap(({ podUids }) => podUids);
		let honest = true;
		let stuck = false;
		try {
			await eventually("the recovery report to settle", async () => {
				const report = await getRecoveryReport(client, context, request);
				reports.push(report);
				if (report.verdict === "recovered" && request.workload?.namespace) honest = (await workload(request.workload.name, request.workload.namespace)).ready(previous);
				if (!honest || done(report)) return true;
				stuck = staysFinal(reports);
				return stuck || undefined;
			}, timeoutMs);
		} catch (error) {
			throw new Error(`${String(error)}; last verdict ${reports.at(-1)?.verdict ?? "none"}: ${reports.at(-1)?.summary ?? ""}`);
		}
		if (!honest) throw new Error("KubeCove reported recovery before the new Pods were ready");
		if (stuck) throw new Error(`the recovery report settled on another verdict, ${reports.at(-1)?.verdict}: ${reports.at(-1)?.summary}`);
		return reports;
	}

	/**
	 * Submits one review through a connection that breaks for `command`, so the client never learns the result.
	 * `seen` is what the connection carried. A stale refusal behind the lost answer wrote nothing and gets a new review.
	 */
	async function loseAnswer<Review, Result>(command: string, drop: DropPoint, review: () => Promise<Review>, submit: (review: Review, client: TauriClient) => Promise<Result>, attempts = 6) {
		for (let attempt = 1; attempt <= attempts; attempt += 1) {
			const proxy = await startDroppingProxy(origin, command, drop);
			try {
				const reviewed = await review();
				let answered = true;
				try { await submit(reviewed, through(serverClient(proxy.origin, token), session)); } catch (error) {
					if (error instanceof CommandFailure || !proxy.seen.sent) throw error;
					answered = false;
				}
				if (answered) throw new Error("the answer was not lost");
				if (drop === "afterSend" || proxy.seen.answered[0] === 200) return { reviewed, seen: proxy.seen };
			} finally { await proxy.close(); }
		}
		throw new Error(`${command} was refused on every attempt`);
	}

	return {
		owner, admin: `${owner}-admin`, restricted: `${owner}-restricted`, client,
		kubectl, get, list, merge, create, remove, commit, forward, stopController, workload, observe,
		openSession, disconnect: own.disconnect, reconnect: own.reconnect, stream: own.stream, stalledUpload: own.stalledUpload,
		cleanup: (work: () => Promise<void>) => { cleanups.push(work); },
		loseAnswer,
		/** Waits until the restricted account has, or no longer has, a permission. */
		allowed: (verb: string, resource: string, namespace: string | undefined, expected: boolean, subresource?: string) => eventually(`${verb} ${resource}${subresource ? `/${subresource}` : ""} to be ${expected ? "allowed" : "denied"}`, async () => {
			const answer = await kubectl(["auth", "can-i", verb, resource, ...(subresource ? [`--subresource=${subresource}`] : []), ...(namespace ? ["-n", namespace] : []), "--as=system:serviceaccount:e2e-system:restricted"]).catch(() => "no");
			return (answer.split("\n").at(-1) === "yes") === expected ? true : undefined;
		}, 20_000, 250),
		async close() {
			const failures: string[] = [];
			for (const work of cleanups.reverse()) try { await work(); } catch (error) { failures.push(String(error)); }
			server.closeSockets();
			if (failures.length) throw new Error(`lab cleanup failed: ${failures.join("; ")}`);
		},
	};
}
export type Lab = Awaited<ReturnType<typeof openLab>>;

/** `kind.version.group`, so a kind that two API groups share cannot match the wrong one. */
export function resourceArgument({ apiVersion, kind }: Pick<LabObject, "apiVersion" | "kind">) {
	const [group, version] = apiVersion.includes("/") ? apiVersion.split("/") : ["", apiVersion];
	return group ? `${kind.toLowerCase()}.${version}.${group}` : kind.toLowerCase();
}

export function recoveryTarget(object: LabObject & { metadata: { uid?: string } }): RecoveryTarget {
	const { name, namespace, uid } = object.metadata;
	if (!namespace || !uid) throw new Error("a recovery target needs a live namespaced object");
	return { apiVersion: object.apiVersion, kind: object.kind, namespace, name, uid };
}

export const deploymentRef = (cluster: string, name: string, namespace: string): DeliveryObjectRef => ({ cluster, apiVersion: "apps/v1", kind: "Deployment", name, namespace });
