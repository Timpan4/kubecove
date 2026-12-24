import { afterEach, describe, expect, test } from "bun:test";
import type { FluxOperationPreview, FluxOperationRequest } from "@/lib/flux-operations-types";
import type { RecoverySnapshot, RecoveryTarget } from "@/lib/recovery-types";
import { configureFluxOperations, executeFluxOperationMock, fluxOperationPreviewMock, fluxOperationSubmissions, fluxOperationUid, fluxRecoverySnapshotMock } from "@/lib/tauri-dev-mock-flux-operations";
import { createMockTauriClient } from "@/lib/tauri-runtime";
import { createFluxOperationSession, type FluxOperationScope, type FluxReview, type FluxSubmission } from "./flux-operation-session";
import { canStillArrive, fluxSubmissionKey, recoveryRequest } from "./flux-submissions";

// Failure modes (ADR 0039):
// 1. A review is submitted twice, before it is ready, or with anything except its ID.
// 2. A refused write (changed object, UID or permission) looks sent, or can be sent again.
// 3. A lost answer is sent again, looks refused, or cannot be observed afterwards.
// 4. A preview or snapshot of an object the user left shows on the next one.
// 5. A write that was sent is forgotten because the view moved on.
// 6. A missing baseline blocks the operation or goes unsaid.
// 7. The baseline is older than the write, so someone else's change counts as the result.

const settle = () => new Promise((resolve) => setTimeout(resolve, 0));
const scopeOf = (name: string): FluxOperationScope => ({
	target: { clusterContext: "mock-dev", apiVersion: "kustomize.toolkit.fluxcd.io/v1", kind: "Kustomization", namespace: "flux-system", name, uid: fluxOperationUid("Kustomization", name) },
	workspaceId: "workspace",
	kubeconfigSourceKey: "KUBECONFIG",
});
const FIRST = scopeOf("platform");
const SECOND = scopeOf("storefront");
const NOW = "2026-06-29T10:00:00.000Z";

type Command = "preview_flux_operation" | "get_recovery_snapshot" | "execute_flux_operation";

function harness({ held = [], failing = {} }: { held?: Command[]; failing?: Partial<Record<Command, string>> } = {}) {
	const waiting: Array<() => void> = [];
	const executed: object[] = [];
	const sent: Command[] = [];
	const handler = <Args extends object, Answer>(command: Command, answer: (args: Args) => Answer) => async (args: Args): Promise<Answer> => {
		sent.push(command);
		if (command === "execute_flux_operation") executed.push({ ...args });
		if (held.includes(command)) await new Promise<void>((resolve) => waiting.push(resolve));
		const failure = failing[command];
		if (failure) throw new Error(failure);
		return answer(args);
	};
	const client = createMockTauriClient({
		preview_flux_operation: handler<{ request: FluxOperationRequest }, FluxOperationPreview>("preview_flux_operation", ({ request }) => fluxOperationPreviewMock(request)),
		get_recovery_snapshot: handler<{ clusterContext: string; target: RecoveryTarget }, RecoverySnapshot>("get_recovery_snapshot", ({ clusterContext, target }) => fluxRecoverySnapshotMock(clusterContext, target)),
		execute_flux_operation: handler("execute_flux_operation", ({ confirmation }: { confirmation: { reviewId: string } }) => executeFluxOperationMock(confirmation.reviewId)),
	});
	const submitted: FluxSubmission[] = [];
	const refused: FluxOperationScope[] = [];
	const session = createFluxOperationSession({
		client,
		onSubmitted: (submission) => submitted.push(submission),
		onRefused: (scope) => refused.push(scope),
		now: () => new Date(NOW),
	});
	let view: FluxReview | null = null;
	session.subscribe((next) => (view = next));
	session.retarget(FIRST);
	return {
		session,
		submitted,
		refused,
		executed,
		sent,
		view: (): FluxReview | null => view,
		release: async () => {
			for (const resolve of waiting.splice(0)) resolve();
			await settle();
		},
	};
}

async function ready(options?: Parameters<typeof harness>[0]) {
	configureFluxOperations("active");
	const run = harness(options);
	await run.session.review("reconcile");
	return run;
}

afterEach(() => configureFluxOperations("base"));

describe("flux operation session", () => {
	test("submits a review once, by its ID alone", async () => {
		const { session, executed, submitted, view } = await ready();
		const reviewId = view()?.preview?.reviewId;
		expect(view()?.status).toBe("ready");
		await Promise.all([session.submit(), session.submit()]);
		await session.submit();
		expect(executed).toEqual([{ confirmation: { reviewId } }]);
		expect(fluxOperationSubmissions()).toBe(1);
		expect(view()).toBeNull();
		expect(submitted.map(({ result }) => result.submission)).toEqual(["accepted"]);
	});

	test("reads the baseline after the confirmation and writes once it is there", async () => {
		const { session, executed, sent, release, view } = await ready({ held: ["get_recovery_snapshot"] });
		expect(sent).toEqual(["preview_flux_operation"]);
		void session.submit();
		void session.submit();
		await settle();
		expect(view()?.status).toBe("submitting");
		expect(executed).toEqual([]);
		await release();
		expect(sent).toEqual(["preview_flux_operation", "get_recovery_snapshot", "execute_flux_operation"]);
	});

	test("leaving the object during the baseline read withdraws the confirmation", async () => {
		const { session, executed, submitted, release } = await ready({ held: ["get_recovery_snapshot"] });
		void session.submit();
		await settle();
		session.retarget(SECOND);
		await release();
		expect(executed).toEqual([]);
		expect(submitted).toEqual([]);
	});

	for (const state of ["changed-after-review", "denied-after-review"] as const) {
		test(`a refused write (${state}) needs a new review`, async () => {
			const { session, submitted, refused, executed, view } = await ready();
			configureFluxOperations(state);
			await session.submit();
			await session.submit();
			expect(executed).toHaveLength(1);
			expect(fluxOperationSubmissions()).toBe(0);
			expect(submitted).toEqual([]);
			expect(refused).toEqual([FIRST]);
			expect(view()?.status).toBe("failed");
			expect(view()?.error).toStartWith("Nothing was written.");
		});
	}

	test("a used review sends nothing and does not say that nothing was written", async () => {
		const { session, view } = await ready();
		const reviewId = view()?.preview?.reviewId;
		await session.submit();
		expect(() => executeFluxOperationMock(reviewId)).toThrow("already submitted");
		expect(fluxOperationSubmissions()).toBe(1);
	});

	test("a lost answer is unconfirmed, observable and never sent again", async () => {
		const { session, submitted, refused, executed, view } = await ready({ failing: { execute_flux_operation: "connection reset" } });
		const observation = view()?.preview?.observation;
		await session.submit();
		await session.submit();
		expect(executed).toHaveLength(1);
		expect(refused).toEqual([]);
		expect(submitted[0]?.result.submission).toBe("unconfirmed");
		const [submission] = submitted;
		if (!submission || !observation) throw new Error("no submission");
		expect(recoveryRequest(submission)).toMatchObject({ ...observation, submittedAt: NOW });
	});

	test("a denied preview offers nothing to submit", async () => {
		const { session, executed, refused, view } = await ready({ failing: { preview_flux_operation: "patch is denied" } });
		// The listed operations can be older than this refusal.
		expect(refused).toEqual([FIRST]);
		expect(view()).toMatchObject({ status: "failed", error: "patch is denied", preview: null });
		await session.submit();
		expect(executed).toEqual([]);
	});

	test("a review of the previous object never shows on the next", async () => {
		configureFluxOperations("active");
		const { session, release, view } = harness({ held: ["preview_flux_operation"] });
		void session.review("reconcile");
		session.retarget(SECOND);
		await release();
		expect(view()).toBeNull();
	});

	test("the same object keeps its review, a replacement drops it", async () => {
		const { session, view } = await ready();
		session.retarget({ ...FIRST, target: { ...FIRST.target } });
		expect(view()?.status).toBe("ready");
		session.retarget({ ...FIRST, target: { ...FIRST.target, uid: "replacement" } });
		expect(view()).toBeNull();
	});

	test("a write that was sent is reported for its own object after the view moved on", async () => {
		const { session, submitted, release, view } = await ready({ held: ["execute_flux_operation"] });
		void session.submit();
		session.close();
		expect(view()?.status).toBe("submitting");
		await settle();
		session.retarget(SECOND);
		await release();
		expect(submitted.map(({ scope }) => scope)).toEqual([FIRST]);
		expect(fluxSubmissionKey(FIRST)).not.toBe(fluxSubmissionKey(SECOND));
	});

	test("a missing baseline is said before the submit and leaves nothing to follow", async () => {
		const { session, submitted, executed, view } = await ready({ failing: { get_recovery_snapshot: "pods are not readable" } });
		await session.submit();
		expect(view()).toMatchObject({ status: "ready", snapshotError: "pods are not readable" });
		expect(executed).toEqual([]);
		await session.submit();
		const [submission] = submitted;
		if (!submission) throw new Error("no submission");
		expect(submission.snapshotError).toBe("pods are not readable");
		expect(recoveryRequest(submission)).toBeNull();
		expect(canStillArrive(submission, undefined)).toBe(false);
	});

	test("a lost answer without a baseline waits for a read that started 15 seconds later", async () => {
		const { session, submitted } = await ready({ failing: { get_recovery_snapshot: "pods are not readable", execute_flux_operation: "connection reset" } });
		await session.submit();
		await session.submit();
		const [submission] = submitted;
		if (!submission) throw new Error("no submission");
		const waits = [undefined, 0, 14_999, 15_000].map((after) => canStillArrive(submission, after === undefined ? after : Date.parse(NOW) + after));
		expect(waits).toEqual([true, true, true, false]);
	});
});
