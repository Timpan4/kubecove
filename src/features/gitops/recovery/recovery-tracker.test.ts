import { afterEach, describe, expect, jest, test } from "bun:test";
import { get } from "svelte/store";
import { ARGO_RECOVERY_REVISION } from "@/lib/tauri-dev-mock-argo-recovery";
import type { RecoveryReport, RecoveryRequest, RecoveryStage, RecoveryVerdict } from "@/lib/recovery-types";
import { RESOURCE_RECOVERY_INTERVAL } from "@/lib/resource-watch";
import { createMockTauriClient } from "@/lib/tauri-runtime";
import { rememberRecoveryOrigin, settleRecoveryOrigin, takeRecoveryOrigin } from "./recovery-origin";
import { createRecoveryTracker, RECOVERY_DEADLINE } from "./recovery-tracker";

const controller = { cluster: "dev", apiVersion: "argoproj.io/v1alpha1", kind: "Application", namespace: "argocd", name: "shop", uid: "uid-shop" };
const request: RecoveryRequest = {
	target: controller,
	action: "argoRetry",
	submittedAt: "2026-12-23T10:00:00Z",
	intendedRevisions: [ARGO_RECOVERY_REVISION],
	snapshot: { readAt: "2026-12-23T10:00:00Z", provider: "argo", controller, resourceVersion: "42", operation: { id: "old" }, appliedRevisions: [], workloads: [], gaps: [] },
};
const started: RecoveryStage = {
	kind: "acknowledged",
	state: "confirmed",
	message: "started",
	evidence: [{ basis: "controllerReport", object: controller, field: "status.operationState.startedAt", recordedAt: "2026-12-23T10:00:05Z" }],
};
const report = (verdict: RecoveryVerdict): RecoveryReport => ({ readAt: "2026-12-23T10:00:10Z", controller, verdict, summary: verdict, stages: [started], workloads: [], gaps: [] });

/** A report whose `kind` stage failed. */
const failed = (kind: "finished" | "revision" | "workload"): RecoveryReport => ({ ...report("notRecovered"), stages: [started, { ...started, kind, state: "failed" }] });

function followed(answer: () => RecoveryReport | Promise<RecoveryReport>, unconfirmed?: string, submittedAt = new Date().toISOString()) {
	const requests: RecoveryRequest[] = [];
	const tracker = createRecoveryTracker(createMockTauriClient({
		get_recovery_report: (args: { request: RecoveryRequest }) => {
			requests.push(args.request);
			return answer();
		},
		cancel_backend_requests: () => true,
	}));
	const stop = tracker.activate();
	tracker.follow("shop", { clusterContext: "dev", request: { ...request, submittedAt } }, { unconfirmed });
	return { requests, tracker, stop, state: () => get(tracker).get("shop") };
}

async function interval() {
	jest.advanceTimersByTime(RESOURCE_RECOVERY_INTERVAL);
	for (let turn = 0; turn < 10; turn += 1) await Promise.resolve();
}

afterEach(() => jest.useRealTimers());

describe("recovery tracking", () => {
	test("reads with the unchanged snapshot until the verdict is settled", async () => {
		jest.useFakeTimers();
		let answer = report("inProgress");
		const { requests, stop, state } = followed(() => answer);
		await interval();
		answer = report("unknown");
		await interval();
		answer = failed("finished");
		await interval();
		const reads = requests.length;
		expect(state()).toMatchObject({ following: false, report: { verdict: "notRecovered" } });
		await interval();
		expect(requests).toHaveLength(reads);
		expect(requests.every((sent) => sent.snapshot.operation.id === "old")).toBe(true);
		// Later reads name the started operation, so another one cannot pass for it.
		expect(requests[0]?.requestToken).toBeUndefined();
		expect(requests.at(-1)?.requestToken).toBe("2026-12-23T10:00:05Z");
		stop();
	});

	test("reads on after a failed workload until it recovers, and stops on a failed operation", async () => {
		jest.useFakeTimers();
		let answer = failed("workload");
		const { requests, stop, state } = followed(() => answer);
		await interval();
		await interval();
		expect(state()).toMatchObject({ following: true, report: { verdict: "notRecovered" } });
		answer = report("recovered");
		await interval();
		expect(state()).toMatchObject({ following: false, report: { verdict: "recovered" } });
		const reads = requests.length;
		await interval();
		expect(requests).toHaveLength(reads);
		stop();
		for (const kind of ["finished", "revision"] as const) {
			const { stop, state } = followed(() => failed(kind));
			await interval();
			expect(state()).toMatchObject({ following: false });
			stop();
			// Flux tries again on its own.
			const flux = followed(() => ({ ...failed(kind), controller: { ...controller, kind: "Kustomization" } }));
			await interval();
			expect(flux.state()).toMatchObject({ following: true });
			flux.stop();
		}
	});

	test("keeps the last report when a read fails, and forgets it with the workspace", async () => {
		jest.useFakeTimers();
		let fail = false;
		const { stop, state } = followed(() => {
			if (fail) throw { kind: "network", message: "connection reset" };
			return report("inProgress");
		});
		await interval();
		fail = true;
		await interval();
		expect(state()).toMatchObject({ following: true, error: "connection reset", report: { verdict: "inProgress" } });
		stop();
		expect(state()).toBeUndefined();
	});

	test("stops on its own at the deadline without calling it a failure", async () => {
		jest.useFakeTimers();
		const { requests, tracker, stop, state } = followed(() => report("inProgress"));
		await interval();
		jest.setSystemTime(Date.now() + RECOVERY_DEADLINE);
		await interval();
		expect(state()).toMatchObject({ following: false, error: null, report: { verdict: "inProgress" } });
		const reads = requests.length;
		await tracker.check("shop");
		expect(requests).toHaveLength(reads + 1);
		stop();
	});

	test("a pending or failed read does not unblock a lost answer, and neither does an early report", async () => {
		jest.useFakeTimers();
		const unconfirmedReport: RecoveryReport = { ...report("superseded"), stages: [{ ...started, kind: "accepted", state: "unknown" }] };
		let release: (value: RecoveryReport) => void = () => {};
		let answer: () => RecoveryReport | Promise<RecoveryReport> = () => new Promise((resolve) => {
			release = resolve;
		});
		const { requests, tracker, stop, state } = followed(() => answer(), "timed out");
		for (let turn = 0; turn < 5; turn += 1) await Promise.resolve();
		let checked = false;
		const check = tracker.check("shop").then(() => {
			checked = true;
		});
		for (let turn = 0; turn < 10; turn += 1) await Promise.resolve();
		expect(checked).toBe(false);
		expect(requests).toHaveLength(1);
		expect(tracker.blocks("shop")).toBe(true);
		// This read started right after the submission, however late it answers.
		jest.setSystemTime(Date.now() + 20_000);
		release(unconfirmedReport);
		await check;
		expect(state()).toMatchObject({ blocking: true, following: true, unconfirmed: "timed out" });
		answer = () => {
			throw { kind: "network", message: "connection reset" };
		};
		await tracker.check("shop");
		expect(state()).toMatchObject({ blocking: true, error: "connection reset" });
		// An operation that can be this one still runs, or the Application could not be read.
		const unsettled: RecoveryStage[][] = [
			[...unconfirmedReport.stages, { ...started, kind: "finished", state: "waiting" }],
			[{ ...started, kind: "accepted", state: "unknown", evidence: [] }],
		];
		for (const stages of unsettled) {
			answer = () => ({ ...unconfirmedReport, stages });
			await tracker.check("shop");
			expect(state()).toMatchObject({ blocking: true, following: true, error: null });
		}
		answer = () => unconfirmedReport;
		await tracker.check("shop");
		expect(state()).toMatchObject({ blocking: false, following: false, unconfirmed: "timed out" });
		stop();
	});
});

test("the wait starts when the answer was lost, not when the operation was sent", async () => {
	const nothing: RecoveryReport = { ...report("unknown"), stages: [{ ...started, kind: "accepted", state: "unknown" }] };
	const { tracker, stop, state } = followed(() => nothing, "timed out", new Date(Date.now() - 20_000).toISOString());
	await tracker.check("shop");
	expect(state()).toMatchObject({ blocking: true, following: true });
	stop();
});

test("a changed workload does not confirm a lost resource action", async () => {
	const applicable = (state: "waiting" | "confirmed"): RecoveryReport => ({ ...report("inProgress"), stages: [{ ...started, kind: "accepted", state: "notApplicable", evidence: [] }, { ...started, kind: "workload", state }] });
	let answer = applicable("waiting");
	const { tracker, stop, state } = followed(() => answer, "timed out");
	await tracker.check("shop");
	expect(state()).toMatchObject({ blocking: true, unconfirmed: "timed out" });
	answer = applicable("confirmed");
	await tracker.check("shop");
	expect(state()).toMatchObject({ blocking: true, unconfirmed: "timed out" });
	stop();
});

test("the workload a user came from answers once, for its own controller only", () => {
	const pod = { cluster: "dev", kind: "Pod", namespace: "shop", name: "web-0", uid: "uid-web" };
	rememberRecoveryOrigin(controller, pod);
	expect(takeRecoveryOrigin({ ...controller, name: "other" })).toBeUndefined();
	expect(takeRecoveryOrigin(controller)).toBeUndefined();
	rememberRecoveryOrigin(controller, pod);
	expect(takeRecoveryOrigin(controller)).toEqual({ ...pod, apiVersion: "v1" });
	expect(takeRecoveryOrigin(controller)).toBeUndefined();
	// The navigation that opens it keeps the origin, and any later one forgets it.
	rememberRecoveryOrigin(controller, pod);
	settleRecoveryOrigin(controller);
	expect(takeRecoveryOrigin(controller)).toBeDefined();
	for (const later of [null, pod, controller]) {
		rememberRecoveryOrigin(controller, pod);
		settleRecoveryOrigin(controller);
		settleRecoveryOrigin(later);
		expect(takeRecoveryOrigin(controller)).toBeUndefined();
	}
	rememberRecoveryOrigin(controller, { ...pod, kind: "Service" });
	expect(takeRecoveryOrigin(controller)).toBeUndefined();
});
