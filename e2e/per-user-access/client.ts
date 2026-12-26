//! A browser's side of the KubeCove server: provider sign-in, session, commands and channel socket.
import assert from "node:assert/strict";
import WebSocket from "ws";
import type { AccessRefusal, KubecoveUserUpdate } from "../../src/lib/account-types";
import type { PodLogStreamRequest } from "../../src/lib/log-types";
import type { PlanConfirmation, PlanRequest, PlanRunRequest } from "../../src/lib/plans-types";
import type { JsonObject, PodExecSessionRequest } from "../../src/lib/types";
import type { Person, startProvider } from "./provider";

type RequestBody = JsonObject | { update: KubecoveUserUpdate } | { request: PodExecSessionRequest | PodLogStreamRequest; channel: string } | { request: PlanRequest | PlanRunRequest } | { confirmation: PlanConfirmation };

/** Far below the five-minute reconnect grace, and above one missed watch event. */
export const REVOCATION_MS = 5_000;

function cookies(response: Response): string {
	return response.headers.getSetCookie().map((cookie) => cookie.split(";")[0]).filter((cookie) => cookie.indexOf("=") < cookie.length - 1).join("; ");
}

export function serverClient(origin: string, provider: ReturnType<typeof startProvider>, tls: { ca: string }) {
	const request = (path: string, init: RequestInit = {}) => {
		const headers = new Headers(init.headers);
		headers.set("Origin", origin);
		return fetch(new URL(path, origin), { ...init, headers, redirect: "manual", tls });
	};
	const post = (path: string, body: RequestBody, headers: Record<string, string>) => request(path, { method: "POST", headers: { "Content-Type": "application/json", ...headers }, body: JSON.stringify(body) });
	return {
		post,
		answers: () => request("/api/v1/auth").then((response) => response.ok, () => false),
		/** Runs the provider's sign-in and returns the browser's cookies. */
		async signIn(person: Person): Promise<string> {
			const begin = await post("/api/v1/oidc/login", {}, {});
			assert.equal(begin.status, 200, `sign-in starts: ${await begin.clone().text()}`);
			const { authorizationUrl }: { authorizationUrl: string } = await begin.json();
			const granted = await fetch(provider.authorizeAs(authorizationUrl, person), { redirect: "manual", tls });
			const callback = await request(granted.headers.get("location") ?? "", { headers: { Cookie: cookies(begin) } });
			const cookie = cookies(callback);
			assert.ok(cookie, `sign-in finishes for ${person.sub}: ${callback.status}`);
			return cookie;
		},
		openSession: (cookie: string, headers: Record<string, string> = {}) => post("/api/v1/session", {}, { Cookie: cookie, ...headers }),
		async open(cookie: string) {
			const response = await post("/api/v1/session", {}, { Cookie: cookie });
			assert.equal(response.status, 200, `a session opens: ${await response.clone().text()}`);
			const { resumeToken }: { resumeToken: string } = await response.json();
			const raw = (command: string, args: RequestBody, headers: Record<string, string> = {}) => post(`/api/v1/invoke/${command}`, args, { Cookie: cookie, "X-Kubecove-Session": resumeToken, ...headers });
			return {
				resumeToken, raw,
				async call<Result>(command: string, args: RequestBody = {}): Promise<Result> {
					const result = await raw(command, args);
					assert.equal(result.status, 200, `${command}: ${await result.clone().text()}`);
					return result.json();
				},
				/** `closed` resolves with the text frames received when the server closes the socket. */
				async connect() {
					const url = new URL("/api/v1/channels", origin);
					url.protocol = "wss:";
					url.searchParams.set("resumeToken", resumeToken);
					const socket = new WebSocket(url, { headers: { Cookie: cookie, Origin: origin }, ca: tls.ca });
					const frames: string[] = [];
					const binary: Uint8Array[] = [];
					socket.on("message", (data, isBinary) => {
						const bytes = Array.isArray(data) ? Buffer.concat(data) : Buffer.from(new Uint8Array(data));
						if (isBinary) binary.push(bytes);
						else frames.push(bytes.toString("utf8"));
					});
					const closed = new Promise<string[]>((done) => socket.once("close", () => done(frames)));
					await new Promise<void>((opened, failed) => {
						socket.once("open", () => opened());
						socket.once("error", failed);
					});
					return { closed, frames, binary, send: (data: string | Uint8Array) => socket.send(data), close: () => socket.close() };
				},
			};
		},
	};
}

export type Server = ReturnType<typeof serverClient>;
export type Session = Awaited<ReturnType<Server["open"]>>;
export type Channel = Awaited<ReturnType<Session["connect"]>>;

export async function refusal(server: Server, cookie: string): Promise<AccessRefusal> {
	const response = await server.openSession(cookie);
	assert.equal(response.status, 403, `access is refused: ${await response.clone().text()}`);
	const { access }: { access: AccessRefusal } = await response.json();
	return access;
}

export async function closesSoon(closed: Promise<string[]>, why: string, limit = REVOCATION_MS): Promise<string[]> {
	const started = Date.now();
	const frames = await Promise.race([closed, Bun.sleep(limit).then(() => null)]);
	assert.ok(frames, `${why}: the session stayed open for ${Date.now() - started} ms`);
	return frames;
}
