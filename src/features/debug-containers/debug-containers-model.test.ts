import { describe, expect, test } from "bun:test";
import type { DebugContainerObservation, DebugContainerState, DebugContainerStatus } from "@/lib/debug-containers-types";
import { debugContainers, debugRequest, initialDraft, lostPod, pollInterval, statusText, unavailableReason, watchedContainers, withImage } from "./debug-containers-model";

// Failure modes:
// 1. An older read hides a container, or puts back a status that a later read replaced.
// 2. Polling goes on after the Pod or the container is settled, or stops while it can still change.
// 3. An image without the chosen shell is sent with that shell.
// 4. A blocked Pod shows no reason.

const target = { clusterContext: "dev", namespace: "payments", podName: "api-0", podUid: "uid-1" };
const row = (name: string, status: Partial<DebugContainerStatus> = {}): DebugContainerStatus =>
	({ name, image: "busybox:1", phase: "pending", failing: false, attachable: false, ...status });
const seen = (container?: DebugContainerStatus, pod: DebugContainerObservation["pod"] = "current"): DebugContainerObservation =>
	({ pod, container, observedAt: "2026-12-24T10:00:00Z" });
const state = (patch: Partial<DebugContainerState> = {}): DebugContainerState => ({
	target,
	available: true,
	permissions: [],
	images: [
		{ reference: "busybox:1", purpose: "Tools", shells: ["sh"] },
		{ reference: "netshoot:1", purpose: "Network", shells: ["bash", "sh"] },
	],
	targetContainers: [{ name: "app", running: true }],
	defaultTargetContainer: "app",
	sharesProcessNamespace: false,
	hostProcesses: false,
	debugContainers: [],
	...patch,
});

describe("debug containers", () => {
	test("each container shows the later of two reads, and one found by either read stays listed", () => {
		const running = row("a", { phase: "running" });
		const listed = state({ debugContainers: [row("a")] });
		expect(debugContainers({ data: listed, at: 1 }, { data: new Map([["a", seen(running)]]), at: 2 })).toEqual([running]);
		expect(debugContainers({ data: state({ debugContainers: [running] }), at: 2 }, { data: new Map([["a", seen(row("a"))]]), at: 1 })).toEqual([running]);
		// The list was read before the write, but answered after the status.
		expect(debugContainers({ data: state(), at: 2 }, { data: new Map([["a", seen(running)]]), at: 1 })).toEqual([running]);
	});

	test("polling ends when nothing can change", () => {
		const every = (...rows: DebugContainerObservation[]) => pollInterval(new Map(rows.map((entry, index) => [String(index), entry])));
		expect(every(seen(row("a")))).toBe(2_000);
		expect(every(seen(row("a", { phase: "waiting", failing: true })))).toBe(10_000);
		expect(every(seen())).toBe(10_000);
		expect(every(seen(row("a", { phase: "running" })), seen(row("b", { phase: "terminated" })))).toBe(false);
		expect(every(seen(row("a")), seen(undefined, "replaced"))).toBe(false);
		expect(every(seen(undefined, "gone"))).toBe(false);
	});

	test("only starting containers and the requested one are read by name", () => {
		const current = state({ debugContainers: [row("b", { phase: "running" }), row("c")] });
		expect(watchedContainers(current, "a")).toEqual(["a", "c"]);
		expect(watchedContainers(current, undefined)).toEqual(["c"]);
	});

	test("a Pod that is gone or replaced is named", () => {
		expect(lostPod(new Map([["a", seen(undefined, "replaced")]]))).toStartWith("The Pod was replaced.");
		expect(lostPod(new Map([["a", seen(undefined, "gone")]]))).toBe("This Pod no longer exists.");
		expect(lostPod(new Map([["a", seen()]]))).toBeNull();
	});

	test("an image limits the shell, and a typed image is required", () => {
		const current = state();
		const netshoot = withImage(initialDraft(current), current, "netshoot:1");
		expect(withImage({ ...netshoot, shell: "bash" }, current, "busybox:1").shell).toBe("sh");
		const typed = withImage(netshoot, current, "");
		expect(debugRequest(target, { ...typed, customImage: "  " })).toBeNull();
		expect(debugRequest(target, { ...typed, customImage: " tools:1 ", targetContainer: "" }, "KUBECONFIG")).toEqual({
			target, image: "tools:1", shell: "sh", profile: "general", kubeconfigEnvVar: "KUBECONFIG",
		});
	});

	test("the Pod's own reason comes before a denied permission", () => {
		const permissions = [{ allowed: false, reason: "Denied", requiredPermission: "patch pods/ephemeralcontainers" }];
		expect(unavailableReason(state({ available: false, permissions, blockedReason: "Mirror Pod" }))).toBe("Mirror Pod");
		expect(unavailableReason(state({ available: false, permissions }))).toBe("Denied");
		expect(unavailableReason(state({ available: false }))).not.toBeNull();
	});

	test("an exit code is shown only when the kubelet gave one", () => {
		expect(statusText(row("a", { phase: "terminated", exitCode: 137 }))).toBe("Exited with code 137");
		expect(statusText(row("a", { phase: "terminated" }))).toBe("Ended");
		expect(statusText(row("a", { phase: "waiting", reason: "ErrImagePull" }))).toBe("ErrImagePull");
	});
});
