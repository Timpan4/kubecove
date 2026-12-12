import { expect, test } from "bun:test";

// Bun loads the rune module directly. These checks only need the initial prompt state.
async function loadSessions() {
	const previous = Object.getOwnPropertyDescriptor(globalThis, "$state");
	Object.assign(globalThis, { $state: <T>(value: T) => value });
	try {
		return await import("../src/features/live-sessions/openExecSessions.svelte");
	} finally {
		if (previous) Object.defineProperty(globalThis, "$state", previous);
		else Reflect.deleteProperty(globalThis, "$state");
	}
}

test("a rejected tab stop keeps navigation waiting for its pending sibling", async () => {
	const { pendingExecStop, registerOpenExecSessions, stopOpenExecSessions } = await loadSessions();
	const sibling = Promise.withResolvers<boolean>();
	const tab = { sessions: () => [], show: () => {} };
	const removeFailed = registerOpenExecSessions({ ...tab, stopAll: () => Promise.reject(new Error("stop failed")) });
	const removePending = registerOpenExecSessions({ ...tab, stopAll: () => sibling.promise });
	try {
		const result = stopOpenExecSessions([]);
		const shared = pendingExecStop();
		expect(shared).not.toBeNull();
		// Let the rejection propagate through any early completion handlers.
		await Bun.sleep(0);
		expect(pendingExecStop()).toBe(shared);
		sibling.resolve(true);
		expect(await shared).toBe(false);
		expect(await result).toBe(false);
		expect(pendingExecStop()).toBeNull();
	} finally {
		sibling.resolve(true);
		removePending();
		removeFailed();
	}
});

test("a new terminal blocks the approved leave but can receive its own review", async () => {
	const guard = await loadSessions();
	const { ExecStart } = await import("../src/features/live-sessions/execReview");
	const stopped = Promise.withResolvers<boolean>();
	const remove = guard.registerOpenExecSessions({ sessions: () => [], show: () => {}, stopAll: () => stopped.promise });
	const leave = guard.stopOpenExecSessions([]);
	const shared = guard.pendingExecStop();
	const next = { startKey: new ExecStart(), id: "new", podName: "api", container: "app", command: ["sh"] };
	const removeNew = guard.registerOpenExecSessions({ sessions: () => [next], show: () => {}, stopAll: () => Promise.resolve(false) });
	try {
		stopped.resolve(true);
		expect(await leave).toBe(false);
		expect(await shared).toBe(true);
		const review = guard.confirmStoppingExecSessions();
		expect(guard.pendingStopPrompt.current?.sessions).toEqual([next]);
		guard.answerStopPrompt(false);
		expect(await review).toBe(false);
	} finally {
		guard.answerStopPrompt(false);
		removeNew();
		remove();
	}
});

test("a superseded inventory read does not keep a finished stop pending", async () => {
	const guard = await loadSessions();
	const { confirmWorkspaceSessionStop, pendingWorkspaceStop } = await import("../src/features/live-sessions/workspaceSessionGuard");
	const { createMockTauriClient } = await import("../src/lib/tauri-runtime");
	const check = Promise.withResolvers<never[]>();
	const verifying = Promise.withResolvers<void>();
	let stopped = false;
	let current = true;
	const client = createMockTauriClient({
		list_port_forwards: () => {
			if (!stopped) return [{ id: "f", clusterContext: "old", status: "listening" }];
			verifying.resolve();
			return check.promise;
		},
		list_pod_exec_sessions: [],
		stop_port_forward: () => { stopped = true; return true; },
	});
	const scope = { allowedClusterContexts: ["new"], kubeconfigSourceKey: "local" };
	const leave = confirmWorkspaceSessionStop(client, scope, () => current);
	try {
		await Bun.sleep(0);
		expect(guard.pendingStopPrompt.current).not.toBeNull();
		guard.answerStopPrompt(true);
		await verifying.promise;
		current = false;
		expect(pendingWorkspaceStop()).toBeNull();
	} finally {
		guard.answerStopPrompt(false);
		check.resolve([]);
		await leave;
	}
});
