import { beforeEach, describe, expect, test } from "bun:test";
import type { HelmOperationConfirmation, HelmOperationRun } from "@/lib/helm-operations-types";
import { previewHelmOperation } from "@/lib/tauri-helm-operations";
import { configureHelmOperations, helmOperationsHandlers, helmOperationSubmissions } from "@/lib/tauri-dev-mock-helm-operations";
import { createMockTauriClient } from "@/lib/tauri-runtime";
import { createHelmOperationSession, type HelmOperationView, MAX_READ_FAILURES } from "./helm-operation-session";

// Failure modes (ADR 0050):
// 1. A review is started twice, or a lost start is sent again.
// 2. A refusal looks like a started run, or an open answer looks like a refusal.
// 3. An earlier run of the same release is taken for the one that was just started.
// 4. A run that the backend lost, or that cannot be read, reads as completed.
// 5. A review of a form that was left shows up later.

const target = { clusterContext: "mock-dev", namespace: "operations", name: "operations" };
const settle = () => new Promise<void>((resolve) => setTimeout(resolve, 0));

function harness(overrides: { start?: (confirmation: HelmOperationConfirmation) => HelmOperationRun; run?: () => HelmOperationRun; list?: () => HelmOperationRun[] } = {}) {
	let starts = 0;
	let finished = 0;
	const client = createMockTauriClient({
		...helmOperationsHandlers,
		start_helm_operation: ({ confirmation }: { confirmation: HelmOperationConfirmation }) => {
			starts += 1;
			return overrides.start ? overrides.start(confirmation) : helmOperationsHandlers.start_helm_operation({ confirmation });
		},
		...(overrides.run && { get_helm_operation_run: overrides.run }),
		...(overrides.list && { list_helm_operation_runs: overrides.list }),
	});
	const session = createHelmOperationSession({ client, onFinished: () => (finished += 1), wait: settle });
	let view: HelmOperationView | null = null;
	session.subscribe((next) => (view = next));
	const read = () => previewHelmOperation(client, { target, intent: { operation: "uninstall", expectedRevision: 1, keepHistory: false } });
	return { session, read, view: (): HelmOperationView | null => view, starts: () => starts, finished: () => finished };
}
async function until(done: () => boolean) {
	for (let turn = 0; turn < 200 && !done(); turn += 1) await settle();
	expect(done()).toBe(true);
}

beforeEach(() => configureHelmOperations("base"));

describe("start", () => {
	test("sends a review once", async () => {
		const { session, read, view, starts, finished } = harness();
		await session.review(read);
		await Promise.all([session.start(), session.start()]);
		await session.start();
		expect(starts()).toBe(1);
		expect(view()).toMatchObject({ phase: "finished", run: { state: "completed" } });
		expect(finished()).toBe(1);
	});
	test("a changed release is refused with nothing written, and the review is used", async () => {
		const { session, read, view, starts } = harness();
		await session.review(read);
		configureHelmOperations("changed-after-review");
		await session.start();
		expect(view()).toMatchObject({ phase: "refused", run: null });
		expect(helmOperationSubmissions()).toBe(0);
		await session.start();
		expect(starts()).toBe(1);
	});
	test("a lost answer finds its own run and not an earlier one of this release", async () => {
		const { session, read, view, starts } = harness({
			start: (confirmation) => {
				helmOperationsHandlers.start_helm_operation({ confirmation });
				throw { kind: "transport", message: "connection reset" };
			},
		});
		await session.review(read);
		await session.start();
		const first = view()?.run?.runId;
		await session.review(read);
		await session.start();
		expect(view()?.phase).toBe("finished");
		expect(view()?.run?.runId).not.toBe(first);
		expect(starts()).toBe(2);
	});
	test("an answer that no run explains stays unknown, and checking sends nothing", async () => {
		const { session, read, view, starts } = harness({ start: () => { throw { kind: "transport", message: "connection reset" }; } });
		await session.review(read);
		await session.start();
		expect(view()).toMatchObject({ phase: "unknown", run: null });
		await session.check();
		await session.start();
		expect(view()?.phase).toBe("unknown");
		expect(starts()).toBe(1);
	});
});

describe("run", () => {
	test("a run that the session no longer has is lost, not completed", async () => {
		let gone = false;
		const { session, read, view, finished } = harness({
			run: () => { throw { kind: "notFound", message: "no such run" }; },
			list: () => gone ? [] : helmOperationsHandlers.list_helm_operation_runs(),
		});
		await session.review(read);
		configureHelmOperations("run-holds");
		await session.start();
		expect(view()?.phase).toBe("running");
		gone = true;
		await until(() => view()?.phase === "lost");
		expect(finished()).toBe(1);
	});
	test("reading ends after several failures and goes on when asked", async () => {
		let down = false;
		const unreachable = () => { throw new Error("unreachable"); };
		const { session, read, view } = harness({
			run: () => down ? unreachable() : helmOperationsHandlers.list_helm_operation_runs()[0],
			list: () => down ? unreachable() : helmOperationsHandlers.list_helm_operation_runs(),
		});
		await session.review(read);
		configureHelmOperations("run-holds");
		await session.start();
		down = true;
		await until(() => view()?.paused === true);
		expect(view()).toMatchObject({ phase: "running" });
		expect(MAX_READ_FAILURES).toBeGreaterThan(1);
		down = false;
		configureHelmOperations("run-finishes");
		await session.check();
		await until(() => view()?.phase === "finished");
		expect(view()?.error).toBeNull();
	});
	test("a stop reports what was not started", async () => {
		const { session, read, view } = harness();
		await session.review(read);
		configureHelmOperations("run-holds");
		await session.start();
		await session.stop();
		expect(view()).toMatchObject({ phase: "finished", stopping: false, run: { state: "stopped" } });
	});
	test("another view of the release follows a run that still goes on", async () => {
		const first = harness();
		await first.session.review(first.read);
		configureHelmOperations("run-holds");
		await first.session.start();
		first.session.reset();
		const second = harness();
		await second.session.reconnect((run) => run.target.name === target.name);
		expect(second.view()).toMatchObject({ phase: "running", preview: null });
		second.session.reset();
		expect(second.starts()).toBe(0);
	});
});

test("a review that was left does not come back", async () => {
	const { session, read, view } = harness();
	let answer = () => {};
	const held = session.review(async () => {
		await new Promise<void>((resolve) => (answer = resolve));
		return read();
	});
	session.change();
	answer();
	await held;
	expect(view()).toBeNull();
});
