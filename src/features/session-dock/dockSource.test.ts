import { expect, test } from "bun:test";
import type { ResourceSummary } from "@/lib/types";

// Bun loads the rune module directly, with plain values for its state.
async function loadDock() {
	const previous = Object.getOwnPropertyDescriptor(globalThis, "$state");
	const state = Object.assign(<T>(value: T) => value, { raw: <T>(value: T) => value });
	Object.assign(globalThis, { $state: state });
	try {
		return (await import("./dock.svelte")).sessionDock;
	} finally {
		if (previous) Object.defineProperty(globalThis, "$state", previous);
		else Reflect.deleteProperty(globalThis, "$state");
	}
}

const start = {
	resource: { cluster: "dev", kind: "Pod", namespace: "payments", name: "api", health: "healthy", age: "1d" } satisfies ResourceSummary,
	container: "app",
	command: ["/bin/sh"],
};

test("a tab opened before the source was known survives its first read, not a change", async () => {
	const dock = await loadDock();
	dock.startExec(start);
	dock.startExec({ ...start, kubeconfigSourceKey: "first" });
	const [unknown] = dock.tabs;
	dock.keepSource("first");
	expect(dock.tabs).toHaveLength(2);
	dock.keepSource("first");
	expect(dock.tabs[0]).toBe(unknown);
	dock.keepSource("second");
	expect(dock.tabs).toHaveLength(0);
});
