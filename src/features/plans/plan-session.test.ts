import { afterEach, beforeEach, describe, expect, test } from "bun:test";
import type { PlanPreview, PlanRequest, PlanRun } from "@/lib/plans-types";
import { configurePlans, plansHandlers, planPreviewMock, planStarts } from "@/lib/tauri-dev-mock-plans";
import { createMockTauriClient } from "@/lib/tauri-runtime";
import { createPlanSession, MAX_READ_FAILURES, type PlanView } from "./plan-session";

// Failure modes (ADR 0045):
// 1. One review starts twice: a double click, a retry after an error, or a lost answer.
// 2. A refused start looks started, or a lost one looks refused.
// 3. An earlier run with the same input is taken for the run of a lost start.
// 4. Polling goes on after the end, after a reset or against a backend that does not answer.
// 5. A run that is gone looks finished.
// 6. An answer for a scope that the user left shows on the next one.

type Command = keyof typeof plansHandlers;
const request: PlanRequest = {
	clusterContext: "mock-dev",
	intent: { source: "bulkAction", action: "restart", targets: ["one", "two"].map((name) => ({ apiVersion: "apps/v1", kind: "Deployment", namespace: "payments", name, uid: name })) },
};
const drain: PlanRequest = { clusterContext: "mock-dev", intent: { source: "nodeDrain", node: "node", uid: "node", options: { deleteEmptyDirData: true, ignoreDaemonSets: true } } };
const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

function harness() {
	const sent: Command[] = [];
	const failing = new Map<Command, unknown>();
	const held = new Map<Command, Promise<void>>();
	const answer = <Args extends object, Answer>(command: Command, handler: (args: Args) => Answer) => async (args: Args): Promise<Answer> => {
		sent.push(command);
		await held.get(command);
		if (failing.has(command)) throw failing.get(command);
		return handler(args);
	};
	const client = createMockTauriClient({
		preview_plan: answer("preview_plan", plansHandlers.preview_plan),
		start_plan: answer("start_plan", plansHandlers.start_plan),
		get_plan_run: answer("get_plan_run", plansHandlers.get_plan_run),
		list_plan_runs: answer("list_plan_runs", plansHandlers.list_plan_runs),
		stop_plan_run: answer("stop_plan_run", plansHandlers.stop_plan_run),
	});
	const ticks: Array<() => void> = [];
	const finished: PlanRun[] = [];
	const session = createPlanSession({ client, onFinished: (run) => finished.push(run), wait: () => new Promise((resolve) => ticks.push(resolve)) });
	let view: PlanView | null = null;
	session.subscribe((next) => (view = next));
	return {
		session, sent, failing, held, finished, ticks,
		view: (): PlanView | null => view,
		count: (command: Command) => sent.filter((item) => item === command).length,
		/** One poll. */
		tick: async () => {
			for (const resolve of ticks.splice(0)) resolve();
			await settle();
		},
	};
}
type Harness = ReturnType<typeof harness>;
const review = (run: Harness, wanted = request) => run.session.review(async (onFailure): Promise<PlanPreview> => planPreviewMock({ ...wanted, onFailure }));
async function finish(run: Harness) {
	for (let round = 0; round < 20 && run.ticks.length; round += 1) await run.tick();
}

beforeEach(() => configurePlans("ready"));
afterEach(() => configurePlans("ready"));

describe("start", () => {
	test("a double confirmation starts one run, and polling ends with it", async () => {
		const run = harness();
		await review(run);
		await Promise.all([run.session.start(), run.session.start()]);
		await run.session.start();
		expect(run.count("start_plan")).toBe(1);
		await finish(run);
		expect(run.view()).toMatchObject({ phase: "finished", run: { state: "completed" } });
		expect(run.finished).toHaveLength(1);
		expect(run.ticks).toHaveLength(0);
		await run.session.start();
		expect(planStarts()).toBe(1);
	});

	test("a review that cannot be confirmed sends nothing", async () => {
		configurePlans("blocked");
		const run = harness();
		await review(run);
		await run.session.start();
		expect(run.sent).toEqual([]);
	});

	test("a refused start is over, and only a new review can start", async () => {
		configurePlans("start-refused");
		const run = harness();
		await review(run);
		await run.session.start();
		expect(run.view()).toMatchObject({ phase: "failed", run: null, error: "Nothing was started. The connection of this context changed since the review." });
		await run.session.start();
		expect(run.count("start_plan")).toBe(1);
	});

	test("a lost answer finds the run that did start", async () => {
		configurePlans("lost-start-answer");
		const run = harness();
		await review(run);
		await run.session.start();
		await finish(run);
		expect(run.view()).toMatchObject({ phase: "finished", error: null });
		expect(run.count("start_plan")).toBe(1);
	});

	test("a lost answer without a run stays unknown, is not sent again and is found later", async () => {
		const run = harness();
		await review(run);
		run.failing.set("start_plan", new Error("connection closed"));
		await run.session.start();
		expect(run.view()?.phase).toBe("unknown");
		await run.session.start();
		await run.session.reviewAgain();
		await run.session.check();
		expect(run.view()?.phase).toBe("unknown");
		expect(run.count("start_plan")).toBe(1);
		// The request arrives after all.
		plansHandlers.start_plan({ confirmation: { reviewId: run.view()?.preview?.reviewId } });
		await run.session.check();
		expect(run.view()?.phase).toBe("running");
	});

	test("a concurrent run with identical input cannot resolve a lost start", async () => {
		const run = harness();
		await review(run);
		run.failing.set("start_plan", new Error("connection closed"));
		await run.session.start();
		const other = planPreviewMock({ ...request, onFailure: "stop" });
		const lost = run.view()?.preview;
		if (!lost?.reviewId || !other.reviewId) throw new Error("Both reviews must be confirmable");
		expect(other.inputDigest).toBe(lost.inputDigest);
		expect(other.reviewId).not.toBe(lost.reviewId);
		plansHandlers.start_plan({ confirmation: { reviewId: other.reviewId } });
		await run.session.check();
		expect(run.view()).toMatchObject({ phase: "unknown", run: null });
	});

	test("an earlier run with the same input is not the lost one", async () => {
		const run = harness();
		await review(run);
		await run.session.start();
		await finish(run);
		await review(run);
		run.failing.set("start_plan", new Error("connection closed"));
		await run.session.start();
		expect(run.view()?.phase).toBe("unknown");
	});

	test("the runs have to be readable first, and the review stays usable", async () => {
		const run = harness();
		await review(run);
		run.failing.set("list_plan_runs", new Error("offline"));
		await run.session.start();
		expect(run.view()?.phase).toBe("ready");
		expect(run.view()?.error).toStartWith("Nothing was started.");
		expect(run.count("start_plan")).toBe(0);
		run.failing.clear();
		await run.session.start();
		expect(run.view()?.phase).toBe("running");
	});
});

describe("run", () => {
	async function waiting() {
		configurePlans("budget-refuses");
		const run = harness();
		await review(run, drain);
		await run.session.start();
		for (let round = 0; round < 4; round += 1) await run.tick();
		expect(run.view()?.run?.items.map(({ state }) => state)).toEqual(["applied", "applied", "running", "pending", "excluded"]);
		return run;
	}

	test("a read error is looked up in the list of runs", async () => {
		const run = await waiting();
		run.failing.set("get_plan_run", new Error("connection closed"));
		await run.tick();
		expect(run.view()).toMatchObject({ phase: "running", error: null });
	});

	test("a run that the list no longer has is lost, not finished", async () => {
		const run = await waiting();
		configurePlans("runs-gone");
		await run.tick();
		expect(run.view()).toMatchObject({ phase: "lost" });
		expect(run.finished).toHaveLength(1);
		expect(run.ticks).toHaveLength(0);
	});

	test("polling ends when nothing answers, and a check resumes it", async () => {
		const run = await waiting();
		run.failing.set("get_plan_run", new Error("offline")).set("list_plan_runs", new Error("offline"));
		for (let round = 0; round < MAX_READ_FAILURES; round += 1) await run.tick();
		expect(run.view()).toMatchObject({ phase: "running", paused: true });
		expect(run.ticks).toHaveLength(0);
		await run.session.check();
		expect(run.view()).toMatchObject({ paused: true });
		run.failing.clear();
		await run.session.check();
		expect(run.view()).toMatchObject({ paused: false, error: null });
		expect(run.ticks).toHaveLength(1);
	});

	test("a read that was sent before the stop does not take the stop back", async () => {
		const run = await waiting();
		let release = () => {};
		const stale = run.view()?.run;
		run.held.set("get_plan_run", new Promise((resolve) => (release = resolve)));
		await run.tick();
		await run.session.stop();
		expect(run.view()?.run?.state).toBe("stopping");
		expect(stale?.state).toBe("running");
		release();
		run.held.clear();
		await settle();
		expect(run.view()?.run?.state).not.toBe("running");
		await finish(run);
		expect(run.view()?.run?.state).toBe("stopped");
	});

	test("a stop that is not confirmed says so, and the run is still followed", async () => {
		const run = await waiting();
		run.failing.set("stop_plan_run", new Error("offline"));
		await run.session.stop();
		await run.tick();
		expect(run.view()).toMatchObject({ phase: "running", stopping: false, error: "The stop could not be confirmed. offline" });
	});

	test("another view follows the run without a second start", async () => {
		const first = await waiting();
		first.session.reset();
		await first.tick();
		expect(first.ticks).toHaveLength(0);
		const second = harness();
		expect(await second.session.reconnect(({ kind }) => kind === "bulkAction")).toBeNull();
		expect(second.view()).toBeNull();
		await second.session.reconnect(({ kind }) => kind === "nodeDrain");
		expect(second.view()).toMatchObject({ phase: "running", open: false });
		configurePlans("budget-allows");
		await finish(second);
		expect(second.view()).toMatchObject({ phase: "finished" });
		expect(planStarts()).toBe(1);
		second.failing.set("list_plan_runs", new Error("offline"));
		second.session.reset();
		expect(await second.session.reconnect(() => true)).toBe("offline");
	});

	test("closing the dialog keeps following the run", async () => {
		const run = await waiting();
		run.session.close();
		configurePlans("budget-allows");
		await finish(run);
		expect(run.view()).toMatchObject({ phase: "finished", open: false });
	});
});

test("a review that answers after a reset or a newer review is dropped", async () => {
	const run = harness();
	const answers: Array<(preview: PlanPreview) => void> = [];
	const slow = () => run.session.review(() => new Promise((resolve) => answers.push(resolve)));
	const first = slow();
	const second = slow();
	const old = { ...planPreviewMock(request), inputDigest: "old" };
	answers[0]?.(old);
	await first;
	expect(run.view()?.phase).toBe("checking");
	run.session.reset();
	answers[1]?.(old);
	await second;
	expect(run.view()).toBeNull();
});

test("another failure policy needs another review", async () => {
	const run = harness();
	await review(run);
	const before = run.view()?.preview?.reviewId;
	await run.session.setFailurePolicy("continue");
	expect(run.view()?.preview).toMatchObject({ onFailure: "continue" });
	expect(run.view()?.preview?.reviewId).not.toBe(before);
});
