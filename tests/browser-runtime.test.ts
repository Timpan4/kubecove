import { afterEach, beforeEach, describe, expect, jest, test } from "bun:test";
import {
	createBrowserTauriClient,
	getBrowserSessionState,
	initializeBrowserSession,
	signOutBrowserEverywhere,
	signOutBrowserSession,
	startBrowserOidcSignIn,
	takeOverBrowserSession,
} from "../src/lib/browser-runtime";
import type { JsonObject } from "../src/lib/types";
import { clearDiagnostics, getDiagnosticsSnapshot, setDiagnosticsEnabled } from "../src/lib/diagnostics";

const originalFetch = globalThis.fetch;
const originalWebSocket = globalThis.WebSocket;
const originalWindow = Object.getOwnPropertyDescriptor(globalThis, "window");
const storage = new Map<string, string>();
let navigation: string | null = null;

class TestWebSocket {
	static instances: TestWebSocket[] = [];
	readyState = 0;
	onopen: (() => void) | null = null;
	onmessage: ((event: { data: string }) => void) | null = null;
	onclose: (() => void) | null = null;
	onerror: (() => void) | null = null;
	closed = false;

	constructor(_url: string) {
		TestWebSocket.instances.push(this);
	}

	close() {
		this.closed = true;
		this.readyState = 3;
	}
}

const browserWindow = {
	location: {
		origin: "https://kubecove.example",
		host: "kubecove.example",
		assign: (url: string) => { navigation = url; },
	},
	navigator: { onLine: true },
	sessionStorage: {
		getItem: (key: string) => storage.get(key) ?? null,
		setItem: (key: string, value: string) => storage.set(key, value),
		removeItem: (key: string) => storage.delete(key),
	},
};
beforeEach(() => {
	Object.defineProperty(globalThis, "window", { configurable: true, value: browserWindow });
	Object.defineProperty(globalThis, "WebSocket", { configurable: true, value: TestWebSocket });
});

type TestResponseBody = JsonObject;
type FetchHandler = (...args: Parameters<typeof fetch>) => ReturnType<typeof fetch>;

function setFetch(handler: FetchHandler): void {
	globalThis.fetch = Object.assign(handler, { preconnect: originalFetch.preconnect });
}

function jsonResponse(body: TestResponseBody, status = 200): Response {
	return new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });
}

afterEach(() => {
	globalThis.fetch = originalFetch;
	Object.defineProperty(globalThis, "WebSocket", { configurable: true, value: originalWebSocket });
	if (originalWindow) Object.defineProperty(globalThis, "window", originalWindow);
	else Reflect.deleteProperty(globalThis, "window");
});

describe("browser OIDC session lifecycle", () => {
	test("starts sign-in with a cookie POST before navigating to the provider", async () => {
		let request: RequestInit | undefined;
		setFetch(async (input: RequestInfo | URL, init?: RequestInit) => {
			expect(String(input)).toBe("https://kubecove.example/api/v1/oidc/login");
			request = init;
			return jsonResponse({ authorizationUrl: "https://identity.example/authorize?state=fixture" });
		});
		await startBrowserOidcSignIn();
		expect(request).toMatchObject({ method: "POST", credentials: "same-origin", cache: "no-store" });
		expect(navigation).toBe("https://identity.example/authorize?state=fixture");
		navigation = null;
		setFetch(async () => jsonResponse({ authorizationUrl: "javascript:alert(1)" }));
		await expect(startBrowserOidcSignIn()).rejects.toThrow("invalid sign-in response");
		expect(navigation).toBeNull();
	});

	test("opens a new OIDC session after a stale resume and returns expired sign-ins to login", async () => {
		storage.set("kubecove-browser-resume", "stale-resume-token");
		const requests: { url: string; init?: RequestInit }[] = [];
		let sessionRequests = 0;
		let authChecks = 0;
		let errorMessage = "Invalid token=diagnostics-fixture-secret";
		let errorKind: string | { toString: null } = "validation";
		setFetch(async (input: RequestInfo | URL, init?: RequestInit) => {
			const url = String(input);
			requests.push({ url, init });
			if (url.endsWith("/api/v1/auth")) {
				authChecks++;
				return jsonResponse({ mode: "oidc", authenticated: authChecks === 1 });
			}
			if (url.endsWith("/api/v1/session")) {
				sessionRequests++;
				if (sessionRequests === 1) return jsonResponse({ error: "Session is no longer available." }, 409);
				if (sessionRequests === 4) return jsonResponse({ error: "Unauthorized" }, 401);
				return jsonResponse({ resumeToken: "current-owner-resume", serverVersion: "test", credentialStore: "memory", sessionGraceSeconds: 30 });
			}
			if (url.endsWith("/api/v1/oidc/logout")) return jsonResponse({});
			if (url.endsWith("/api/v1/invoke/list_namespaces")) {
				return jsonResponse({ kind: errorKind, message: errorMessage }, 400);
			}
			throw new Error(`Unexpected request to ${url}`);
		});

		await initializeBrowserSession();
		expect(requests[1]?.url).toBe("https://kubecove.example/api/v1/session");
		expect(JSON.parse(String(requests[1]?.init?.body))).toEqual({ resumeToken: "stale-resume-token" });
		expect(requests[2]?.url).toBe("https://kubecove.example/api/v1/session");
		expect(JSON.parse(String(requests[2]?.init?.body))).toEqual({});
		expect(sessionRequests).toBe(2);
		expect(getBrowserSessionState()).toMatchObject({ status: "ready", authenticationMode: "oidc" });
		expect(storage.get("kubecove-browser-resume")).toBe("current-owner-resume");

		setDiagnosticsEnabled(true);
		try {
			await expect(createBrowserTauriClient().invoke("list_namespaces")).rejects.toMatchObject({
				kind: "validation",
				message: "Invalid token=[REDACTED]",
			});
			const event = getDiagnosticsSnapshot().frontendEvents.findLast(({ event }) => event === "tauri.invoke.error");
			expect(event?.data).toEqual({ cmd: "list_namespaces", ms: expect.any(Number) });
			errorMessage = 'Proxy rejected {"authorization":"Basic Zml4dHVyZTph","status":401}';
			const safeMessage = 'Proxy rejected {"authorization":"[REDACTED]","status":401}';
			errorKind = { toString: null };
			const error: unknown = await createBrowserTauriClient().invoke("list_namespaces").catch((cause) => cause);
			expect(error).toBeInstanceOf(Error);
			expect(error).toHaveProperty("message", safeMessage);
			const latest = getDiagnosticsSnapshot().frontendEvents.findLast(({ event }) => event === "tauri.invoke.error");
			expect(latest?.data).toEqual({ cmd: "list_namespaces", ms: expect.any(Number) });
			expect(getDiagnosticsSnapshot().traceLines.join("\n")).not.toContain("Proxy rejected");
			expect(error).not.toHaveProperty("kind");
		} finally {
			setDiagnosticsEnabled(false);
			clearDiagnostics();
		}

		let channelMessages = 0;
		const createChannel = createBrowserTauriClient().createChannel;
		if (!createChannel) throw new Error("Browser client must support channels");
		const channel = createChannel<{ value: string }>(() => channelMessages++);
		channel.onmessage({ value: "before" });
		expect(channelMessages).toBe(1);

		await signOutBrowserSession();
		channel.onmessage({ value: "after" });
		expect(channelMessages).toBe(1);
		expect(getBrowserSessionState()).toMatchObject({ status: "login", authenticationMode: "oidc" });
		expect(storage.has("kubecove-browser-resume")).toBe(false);
		expect(requests.at(-1)?.url).toBe("https://kubecove.example/api/v1/oidc/logout");
		expect(requests.at(-1)?.init).toMatchObject({
			method: "POST",
			credentials: "same-origin",
			headers: { "X-Kubecove-Session": "current-owner-resume" },
		});
		expect(TestWebSocket.instances[0]?.closed).toBe(true);

		await takeOverBrowserSession();
		const activeSocket = TestWebSocket.instances.at(-1);
		activeSocket?.onclose?.();
		await new Promise((resolve) => setTimeout(resolve, 0));
		expect(requests.some((request) => request.url.endsWith("/api/v1/auth"))).toBe(true);
		expect(getBrowserSessionState()).toMatchObject({ status: "login", authenticationMode: "oidc" });
		expect(storage.has("kubecove-browser-resume")).toBe(false);

		await takeOverBrowserSession();
		expect(getBrowserSessionState()).toMatchObject({ status: "login", authenticationMode: "oidc" });
		expect(storage.has("kubecove-browser-resume")).toBe(false);
	});

	test("shows why access is refused, reopens after a change and signs out everywhere", async () => {
		TestWebSocket.instances = [];
		storage.clear();
		const paths: string[] = [];
		let refused = true;
		setFetch(async (input: RequestInfo | URL) => {
			const path = new URL(String(input)).pathname;
			paths.push(path);
			if (path === "/api/v1/auth") return jsonResponse({ mode: "oidc", authenticated: true });
			if (path === "/api/v1/session" && refused) {
				return jsonResponse({
					error: "Blocked",
					access: {
						reason: "blocked", title: "Blocked", message: "An admin blocked you.", nextSteps: [],
						user: { issuer: "https://id.example.com/", subject: "6f1c0b7e", userName: "u-6dad79fe775e363fde77c741e01a6e4f", groupsClaim: "groups", ignoredGroups: [], groupsOverage: false },
					},
				}, 403);
			}
			if (path === "/api/v1/session") return jsonResponse({ resumeToken: "resume", serverVersion: "test", credentialStore: "memory", sessionGraceSeconds: 30 });
			if (path === "/api/v1/invoke/list_namespaces") return jsonResponse({ kind: "session", message: "session closed or expired" }, 409);
			return jsonResponse({});
		});

		await takeOverBrowserSession();
		expect(getBrowserSessionState()).toMatchObject({ status: "refused", accessRefusal: { reason: "blocked" } });
		expect(TestWebSocket.instances).toHaveLength(0);

		refused = false;
		await takeOverBrowserSession();
		expect(getBrowserSessionState()).toMatchObject({ status: "ready", accessRefusal: null });

		refused = true;
		TestWebSocket.instances.at(-1)?.onmessage?.({ data: JSON.stringify({ type: "access_changed" }) });
		await new Promise((resolve) => setTimeout(resolve, 0));
		expect(getBrowserSessionState()).toMatchObject({ status: "refused", accessRefusal: { reason: "blocked" } });
		expect(storage.has("kubecove-browser-resume")).toBe(false);

		// A client that slept through the message learns it from its next command.
		refused = false;
		await takeOverBrowserSession();
		refused = true;
		await expect(createBrowserTauriClient().invoke("list_namespaces")).rejects.toThrow();
		await new Promise((resolve) => setTimeout(resolve, 0));
		expect(getBrowserSessionState()).toMatchObject({ status: "refused", accessRefusal: { reason: "blocked" } });

		await signOutBrowserEverywhere();
		expect(paths.at(-1)).toBe("/api/v1/oidc/logout-everywhere");
		expect(getBrowserSessionState()).toMatchObject({ status: "login", accessRefusal: null });
	});

	test("resumes a dropped connection at once and paces a failing one", async () => {
		TestWebSocket.instances = [];
		storage.clear();
		setFetch(async (input: RequestInfo | URL) => {
			const path = new URL(String(input)).pathname;
			if (path === "/api/v1/auth") return jsonResponse({ mode: "oidc", authenticated: true });
			return jsonResponse({ resumeToken: "resume", serverVersion: "test", credentialStore: "memory", sessionGraceSeconds: 30 });
		});
		await takeOverBrowserSession();
		const sockets = TestWebSocket.instances;
		sockets.at(-1)?.onopen?.();
		jest.useFakeTimers();
		/** Drops the newest socket and returns once the session checks have scheduled the retry. */
		const drop = async () => {
			sockets.at(-1)?.onclose?.();
			for (let turn = 0; turn < 50; turn++) await Promise.resolve();
		};
		try {
			jest.advanceTimersByTime(60_000);
			await drop();
			jest.advanceTimersByTime(1);
			expect(sockets).toHaveLength(2);

			await drop();
			jest.advanceTimersByTime(900);
			expect(sockets).toHaveLength(2);
			jest.advanceTimersByTime(100);
			expect(sockets).toHaveLength(3);
		} finally {
			jest.useRealTimers();
			await signOutBrowserSession();
		}
	});
});
