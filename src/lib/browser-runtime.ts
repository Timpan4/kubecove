import "./browser-token-bootstrap";
import type { AccessRefusal } from "./account-types";
import { BROWSER_SESSION_PATH, BROWSER_SESSION_STORAGE_KEY } from "./browser-session-contract";
import { isDiagnosticsEnabled } from "./diagnostics";
import { markProfileIpc, markStartup } from "./startup-marks";
import { writable } from "svelte/store";
import { messageFromError } from "./error-redaction";
import { createChannel, type StreamChannel } from "./stream-channel";
import { traceInvoke, type TauriClient } from "./tauri-runtime";
import type { JsonObject, JsonValue } from "./types";

const CHANNEL_MARKER = "__KUBECOVE_CHANNEL__:";

export type BrowserSessionStatus =
	| "checking"
	| "login"
	| "connecting"
	| "ready"
	| "moved"
	| "refused";

export interface BrowserSessionState {
	status: BrowserSessionStatus;
	error: string | null;
	serverVersion: string | null;
	credentialStore: string | null;
	sessionGraceSeconds: number;
	channelGap: number;
	authenticationMode: "token" | "cloudflareAccess" | "oidc" | null;
	/** Why a verified sign-in has no cluster access, with `refused`. */
	accessRefusal: AccessRefusal | null;
}

const initialState: BrowserSessionState = {
	status: "checking",
	error: null,
	serverVersion: null,
	credentialStore: null,
	sessionGraceSeconds: 0,
	channelGap: 0,
	authenticationMode: null,
	accessRefusal: null,
};

const sessionState = writable<BrowserSessionState>(initialState);
const sessionSnapshot = { ...initialState };
sessionState.subscribe((state) => Object.assign(sessionSnapshot, state));

interface BrowserStartupTokenGlobal {
	__KUBECOVE_STARTUP_TOKEN__?: string;
}

// SAFETY: browser-token-bootstrap owns this optional property and this module consumes it once.
const startupTokenGlobal = globalThis as typeof globalThis & BrowserStartupTokenGlobal;
let startupToken: string | null = startupTokenGlobal.__KUBECOVE_STARTUP_TOKEN__ ?? null;
delete startupTokenGlobal.__KUBECOVE_STARTUP_TOKEN__;
let resumeToken: string | null = null;
let initialization: Promise<void> | null = null;
// downSince is when the link last dropped; it survives retries until a socket opens,
// so the session grace period counts from the first drop.
type SocketLink =
	| { kind: "none" }
	| { kind: "socket"; socket: WebSocket; downSince: number | null }
	| { kind: "down"; downSince: number }
	| { kind: "retry"; timer: ReturnType<typeof setTimeout>; downSince: number };
let link: SocketLink = { kind: "none" };
const RECONNECT_INTERVAL_MS = 1_000;
let connectStartedAt = 0;
const channelIdSeed = new Uint32Array(1);
globalThis.crypto.getRandomValues(channelIdSeed);
let nextChannelId = channelIdSeed[0] * 2 ** 20;
const channels = new Map<number, StreamChannel<unknown>>();

function publish(patch: Partial<BrowserSessionState>): void {
	sessionState.update((current) => ({ ...current, ...patch }));
}

function readStoredResumeToken(): string | null {
	try {
		return window.sessionStorage.getItem(BROWSER_SESSION_STORAGE_KEY);
	} catch {
		return null;
	}
}

function saveResumeToken(value: string): void {
	resumeToken = value;
	try {
		window.sessionStorage.setItem(BROWSER_SESSION_STORAGE_KEY, value);
	} catch {
		// The active page can still resume after a socket drop without sessionStorage.
	}
}

function clearResumeToken(): void {
	resumeToken = null;
	try {
		window.sessionStorage.removeItem(BROWSER_SESSION_STORAGE_KEY);
	} catch {
		// Storage can be disabled by browser policy.
	}
}

function apiUrl(path: string): string {
	return new URL(path, window.location.origin).toString();
}

function parseSessionErrorMessage(cause: unknown, fallback: string): string {
	const message = messageFromError(cause);
	return message && message !== "Unknown error" ? message : fallback;
}

class BrowserSessionHttpError extends Error {
	constructor(message: string, readonly status: number) {
		super(message);
	}
}

function isJsonObject(value: JsonValue | undefined): value is JsonObject {
	return value !== null && value !== undefined && Object(value) === value && !Array.isArray(value);
}

function isString<Value>(value: Value): value is Value & string {
	// oxlint-disable-next-line anti-slop/no-runtime-typeof -- Validate server and WebSocket input without coercion.
	return typeof value === "string";
}

/** The access refusal a session request returned, or null for any other error. */
function accessRefusalFrom(result: JsonValue): AccessRefusal | null {
	if (!isJsonObject(result) || !isJsonObject(result.access)) return null;
	const { reason, title, message, nextSteps, user } = result.access;
	if (!isString(reason) || !isString(title) || !isString(message) || !Array.isArray(nextSteps) || !isJsonObject(user)) return null;
	if (!isString(user.userName) || !isString(user.issuer) || !isString(user.subject) || !Array.isArray(user.ignoredGroups)) return null;
	const access: JsonValue = result.access;
	// SAFETY: the fields the refusal screen reads were checked above. The server serializes `AccessRefusal`.
	return access as JsonValue & AccessRefusal;
}

async function postSession(body: { token?: string; resumeToken?: string }): Promise<void> {
	publish({ status: "connecting", error: null, accessRefusal: null });
	const response = await fetch(apiUrl(BROWSER_SESSION_PATH), {
		method: "POST",
		credentials: "same-origin",
		cache: "no-store",
		headers: { "Content-Type": "application/json" },
		body: JSON.stringify(body),
	});
	const result: JsonValue = await response.json().catch(() => null);
	if (!response.ok && response.status === 401 && sessionSnapshot.authenticationMode === "oidc") {
		returnToOidcSignIn();
		throw new Error("Your sign-in has expired. Sign in again.");
	}
	const refusal = response.status === 403 ? accessRefusalFrom(result) : null;
	if (refusal) {
		closeLink();
		clearResumeToken();
		publish({ status: "refused", error: null, accessRefusal: refusal });
		return;
	}
	if (!response.ok) {
		throw new BrowserSessionHttpError(
			parseSessionErrorMessage(result, `Session request failed (${response.status}).`),
			response.status,
		);
	}
	if (!isJsonObject(result) || !isString(result.resumeToken)
		|| !isString(result.serverVersion) || !isString(result.credentialStore)
		|| Number(result.sessionGraceSeconds) !== result.sessionGraceSeconds) {
		throw new Error("The server returned an invalid session response.");
	}
	saveResumeToken(result.resumeToken);
	// A new session starts a fresh grace period.
	if (link.kind === "socket") link.downSince = null;
	else closeLink();
	publish({
		status: "ready",
		error: null,
		serverVersion: result.serverVersion,
		credentialStore: result.credentialStore,
		sessionGraceSeconds: Number(result.sessionGraceSeconds),
	});
	connectSocket();
}

export function subscribeBrowserSession(
	listener: (state: BrowserSessionState) => void,
): () => void {
	return sessionState.subscribe(listener);
}

export function getBrowserSessionState(): BrowserSessionState {
	return { ...sessionSnapshot };
}

export function initializeBrowserSession(): Promise<void> {
	if (initialization) return initialization;
	initialization = (async () => {
		const response = await fetch(apiUrl("/api/v1/auth"), {
			credentials: "same-origin", cache: "no-store",
		});
		const authentication: JsonValue = await response.json().catch(() => null);
		if (!response.ok || !isJsonObject(authentication)
			|| (authentication.mode !== "token" && authentication.mode !== "cloudflareAccess"
				&& authentication.mode !== "oidc")) {
			throw new Error("Could not check server sign-in. Reload to try again.");
		}
		publish({ authenticationMode: authentication.mode });
		if (authentication.mode === "oidc") {
			startupToken = null;
			if (authentication.authenticated !== true) {
				clearResumeToken();
				publish({ status: "login", error: null });
				return;
			}
			resumeToken = readStoredResumeToken();
			try {
				await resumeOrOpenSession(resumeToken);
			} catch (error) {
				if (error instanceof BrowserSessionHttpError && error.status === 409) {
					publish({ status: "moved", error: parseSessionErrorMessage(error, "Could not open a server session.") });
				} else if (error instanceof Error && error.message === "Your sign-in has expired. Sign in again.") {
					publish({ status: "login", error: null });
				} else {
					publish({ status: "login", error: parseSessionErrorMessage(error, "Could not open server session.") });
				}
			}
			return;
		}
		const token = startupToken;
		startupToken = null;
		if (token) {
			try {
				await postSession({ token });
			} catch (error) {
				publish({ status: "login", error: parseSessionErrorMessage(error, "Could not open server session.") });
			}
			return;
		}

		resumeToken = readStoredResumeToken();
		if (!resumeToken) {
			if (authentication.mode === "cloudflareAccess") {
				try {
					await postSession({});
				} catch (error) {
					publish({ status: "login", error: parseSessionErrorMessage(error, "Cloudflare Access sign-in failed. Reload to try again.") });
				}
				return;
			}
			publish({ status: "login", error: null });
			return;
		}
		try {
			await resumeOrOpenSession(resumeToken);
		} catch (error) {
			if (error instanceof BrowserSessionHttpError && error.status === 401) {
				publish({ status: "login", error: null });
				return;
			}
			publish({ status: "moved", error: parseSessionErrorMessage(error, "The session could not be resumed.") });
		}
	})().catch((error) => {
		publish({ status: "login", error: parseSessionErrorMessage(error, "Could not open server session.") });
	});
	return initialization;
}

export async function loginToBrowserServer(token: string): Promise<void> {
	const cleanToken = token.trim();
	if (!cleanToken) {
		publish({ status: "login", error: "Enter the server token." });
		return;
	}
	cancelRetry();
	try {
		await postSession({ token: cleanToken });
	} catch (error) {
		publish({ status: "login", error: parseSessionErrorMessage(error, "Could not open server session.") });
		throw error;
	}
}

// A closed or expired session cannot be resumed, and other sessions never
// block a new one, so a refused resume opens a new session instead.
async function resumeOrOpenSession(resume: string | null): Promise<void> {
	if (resume) {
		try {
			await postSession({ resumeToken: resume });
			return;
		} catch (error) {
			if (!(error instanceof BrowserSessionHttpError && error.status === 409)) throw error;
			clearResumeToken();
		}
	}
	await postSession({});
}

export async function takeOverBrowserSession(): Promise<void> {
	cancelRetry();
	try {
		// A fresh login opens a new session using the cookie or verified Access identity.
		await postSession({});
	} catch (error) {
		if (sessionSnapshot.authenticationMode === "oidc"
			&& error instanceof Error && error.message === "Your sign-in has expired. Sign in again.") {
			publish({ status: "login", error: null });
			return;
		}
		publish({ status: "moved", error: parseSessionErrorMessage(error, "Could not open a server session.") });
		throw error;
	}
}

export async function startBrowserOidcSignIn(): Promise<void> {
	const response = await fetch(apiUrl("/api/v1/oidc/login"), {
		method: "POST",
		credentials: "same-origin",
		cache: "no-store",
	});
	if (!response.ok) throw new Error(`Could not start sign-in (${response.status}).`);
	const result: JsonValue = await response.json().catch(() => null);
	if (!isJsonObject(result) || !isString(result.authorizationUrl)) {
		throw new Error("The server returned an invalid sign-in response.");
	}
	let authorizationUrl: URL;
	try {
		authorizationUrl = new URL(result.authorizationUrl);
	} catch {
		throw new Error("The server returned an invalid sign-in response.");
	}
	if (authorizationUrl.protocol !== "https:" && authorizationUrl.protocol !== "http:") {
		throw new Error("The server returned an invalid sign-in response.");
	}
	window.location.assign(authorizationUrl.toString());
}

/** Ends every sign-in and session this person has on the server, on all devices. */
export async function signOutBrowserEverywhere(): Promise<void> {
	await signOutThrough("/api/v1/oidc/logout-everywhere");
}

export async function signOutBrowserSession(): Promise<void> {
	await signOutThrough("/api/v1/oidc/logout");
}

async function signOutThrough(path: string): Promise<void> {
	const headers: Record<string, string> = {};
	if (resumeToken) headers["X-Kubecove-Session"] = resumeToken;
	const response = await fetch(apiUrl(path), {
		method: "POST",
		credentials: "same-origin",
		cache: "no-store",
		headers,
	});
	if (!response.ok) throw new Error(`Sign-out failed (${response.status}).`);
	returnToOidcSignIn();
}

function returnToOidcSignIn(): void {
	dropSession();
	publish({ status: "login", error: null, channelGap: 0, accessRefusal: null });
}

function dropSession(): void {
	closeLink();
	clearResumeToken();
	for (const channel of channels.values()) channel.close();
}

/**
 * The server ended this session because the user's groups or permissions changed. Everything
 * on screen was read with the old access, so the new session starts from an empty workspace.
 */
async function reopenAfterAccessChange(): Promise<void> {
	dropSession();
	publish({ channelGap: 0 });
	try {
		await postSession({});
	} catch (error) {
		// An ended sign-in already returned to the login screen.
		if (sessionSnapshot.status === "login") return;
		publish({ status: "moved", error: parseSessionErrorMessage(error, "Could not open a server session.") });
	}
}

function cancelRetry(): void {
	if (link.kind !== "retry") return;
	clearTimeout(link.timer);
	link = { kind: "down", downSince: link.downSince };
}

function closeLink(): void {
	const previous = link;
	link = { kind: "none" };
	if (previous.kind === "retry") clearTimeout(previous.timer);
	if (previous.kind === "socket") previous.socket.close();
}

function socketUrl(): string {
	const url = new URL("/api/v1/channels", window.location.origin);
	url.protocol = url.protocol === "https:" ? "wss:" : "ws:";
	url.searchParams.set("resumeToken", resumeToken ?? "");
	return url.toString();
}

function connectSocket(): void {
	if (link.kind === "socket" && (link.socket.readyState === WebSocket.OPEN || link.socket.readyState === WebSocket.CONNECTING)) return;
	if (sessionSnapshot.status !== "ready" || !resumeToken) return;
	const downSince = link.kind === "none" ? null : link.downSince;
	if (link.kind === "retry") clearTimeout(link.timer);
	connectStartedAt = Date.now();
	const next = new WebSocket(socketUrl());
	const current: Extract<SocketLink, { kind: "socket" }> = { kind: "socket", socket: next, downSince };
	link = current;
	next.onopen = () => {
		if (link !== current) return;
		current.downSince = null;
		publish({ status: "ready", error: null });
	};
	next.onmessage = (event) => {
		if (link !== current || !isString(event.data)) return;
		let message: JsonValue;
		try {
			message = JSON.parse(event.data);
		} catch {
			return;
		}
		if (!isJsonObject(message)) return;
		if (message.type === "session_moved") {
			current.downSince = null;
			publish({ status: "moved", error: null });
			next.close();
			return;
		}
		if (message.type === "access_changed") {
			void reopenAfterAccessChange();
			return;
		}
		if (message.type === "channel_gap") {
			if (Number.isSafeInteger(message.dropped) && Number(message.dropped) >= 0) {
				publish({ channelGap: sessionSnapshot.channelGap + Number(message.dropped) });
			}
			return;
		}
		if (message.type !== "channel" || !Number.isSafeInteger(message.channelId)) return;
		channels.get(Number(message.channelId))?.onmessage(message.message);
	};
	next.onclose = () => {
		if (link !== current) return;
		if (sessionSnapshot.status !== "ready") {
			link = { kind: "none" };
			return;
		}
		link = { kind: "down", downSince: current.downSince ?? Date.now() };
		if (sessionSnapshot.authenticationMode === "oidc") {
			void checkOidcAuthenticationAfterSocketClose();
			return;
		}
		publish({ status: "ready", error: "Connection interrupted. Reconnecting to the current session." });
		scheduleReconnect();
	};
	next.onerror = () => {
		// onclose schedules recovery; avoid logging socket URLs, which contain the resume token.
	};
}

async function checkOidcAuthenticationAfterSocketClose(): Promise<void> {
	try {
		const response = await fetch(apiUrl("/api/v1/auth"), {
			credentials: "same-origin",
			cache: "no-store",
		});
		const authentication: JsonValue = await response.json().catch(() => null);
		if (response.ok && isJsonObject(authentication)
			&& authentication.mode === "oidc" && authentication.authenticated === false) {
			returnToOidcSignIn();
			return;
		}
	} catch {
		// A temporary auth-check failure falls back to the existing session grace retry.
	}
	await reopenIfSessionEnded();
	if (sessionSnapshot.status !== "ready" || link.kind !== "down") return;
	publish({ status: "ready", error: "Connection interrupted. Reconnecting to the current session." });
	scheduleReconnect();
}

/** Opens a new session when the server ended this one and its message was missed. */
async function reopenIfSessionEnded(): Promise<void> {
	const checked = resumeToken;
	if (sessionSnapshot.status !== "ready" || !checked) return;
	const response = await fetch(apiUrl(BROWSER_SESSION_PATH), {
		method: "POST",
		credentials: "same-origin",
		cache: "no-store",
		headers: { "Content-Type": "application/json" },
		body: JSON.stringify({ resumeToken: checked }),
	}).catch(() => null);
	if (resumeToken !== checked || (response?.status !== 409 && response?.status !== 403)) return;
	await reopenAfterAccessChange();
}

function scheduleReconnect(): void {
	if (link.kind !== "down" || !resumeToken) return;
	const { downSince } = link;
	const graceMs = sessionSnapshot.sessionGraceSeconds * 1000;
	const elapsedMs = Date.now() - downSince;
	if (graceMs <= 0 || elapsedMs >= graceMs) {
		link = { kind: "none" };
		clearResumeToken();
		publish({ status: "login", error: sessionSnapshot.authenticationMode === "cloudflareAccess"
			? "The server session expired. Reload to reconnect through Cloudflare Access."
			: sessionSnapshot.authenticationMode === "oidc"
				? "Your sign-in has expired. Sign in again."
				: "The server session expired. Reconnect with the server token." });
		return;
	}
	// A connection that worked is resumed at once. Failing ones start at most once per interval.
	const waitMs = Math.max(0, RECONNECT_INTERVAL_MS - (Date.now() - connectStartedAt));
	link = {
		kind: "retry",
		timer: setTimeout(() => {
			link = { kind: "down", downSince };
			connectSocket();
		}, Math.min(waitMs, graceMs - elapsedMs)),
		downSince,
	};
}

function createBrowserChannel<T>(onMessage: (message: T) => void): StreamChannel<T> {
	const id = nextChannelId++;
	const channel = createChannel(id, onMessage, () => {
		channels.delete(id);
		if (resumeToken && window.navigator.onLine) {
			void fetch(apiUrl(`/api/v1/channels/${id}/close`), {
				method: "POST",
				credentials: "same-origin",
				keepalive: true,
				headers: { "X-Kubecove-Session": resumeToken },
			}).catch(() => {
				// The server removes channels when their owner grace window expires.
			});
		}
	});
	// SAFETY: typed command wrappers choose T to match the Rust channel's serialized payload.
	channels.set(id, channel as StreamChannel<unknown>);
	return Object.assign(channel, { toJSON: () => `${CHANNEL_MARKER}${id}` });
}

let browserClient: TauriClient | null = null;

export function createBrowserTauriClient(): TauriClient {
	if (browserClient) return browserClient;
	browserClient = {
		createChannel: createBrowserChannel,
		invoke: async <T, Args extends object = object>(
			command: string,
			args?: Args,
		): Promise<T> => traceInvoke(command, args, async () => {
			const measured = isDiagnosticsEnabled() || process.env.KUBECOVE_PUBLIC_PROFILE === "true";
			const started = measured ? performance.now() : 0;
			let succeeded = false;
			try {
				if (sessionSnapshot.status !== "ready" || !resumeToken) {
					throw new Error("Open a KubeCove server session before invoking commands.");
				}
				const response = await fetch(apiUrl(`/api/v1/invoke/${encodeURIComponent(command)}`), {
					method: "POST",
					credentials: "same-origin",
					cache: "no-store",
					headers: {
						"Content-Type": "application/json",
						"X-Kubecove-Session": resumeToken,
					},
					body: JSON.stringify(args ?? {}),
				});
				const result: JsonValue = await response.json().catch(() => null);
				if (!response.ok) {
					if (response.status === 401 && sessionSnapshot.authenticationMode === "oidc") {
						returnToOidcSignIn();
					}
					// Terminals and port forwards use the same kind, so ask about this session.
					if (response.status === 409 && sessionSnapshot.authenticationMode === "oidc") void reopenIfSessionEnded();
					const error = new Error(parseSessionErrorMessage(result, `Command ${command} failed (${response.status}).`));
					// oxlint-disable-next-line anti-slop/no-runtime-typeof -- The optional HTTP error field is untrusted JSON.
					if (isJsonObject(result) && typeof result.kind === "string") Object.assign(error, { kind: result.kind });
					throw error;
				}
				succeeded = true;
				if (measured && command === "get_kubeconfig_sources") markStartup("kubeconfig-ready");
				// SAFETY: typed command wrappers select T from the matching Rust serde result contract.
				return result as T;
			} finally {
				if (measured) markProfileIpc(command, started, succeeded, measured);
			}
		}),
	};
	return browserClient;
}
