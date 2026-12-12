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
