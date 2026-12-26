import { afterEach, describe, expect, test } from "bun:test";
import type { DebugContainerRequest, DebugContainerResult } from "@/lib/debug-containers-types";
import { type DebugContainerMockState, configureDebugContainers, debugContainerSubmissions, executeDebugContainerMock, previewDebugContainerMock } from "@/lib/tauri-dev-mock-debug-containers";
import { createMockTauriClient } from "@/lib/tauri-runtime";
import { createDebugContainerSession, type DebugReview } from "./debug-container-session";

// Failure modes (ADR 0048):
// 1. A review is submitted twice, before it is ready, or with anything except its ID.
// 2. A refused write (changed Pod, UID or permission) looks sent, or can be sent again.
// 3. A lost answer is sent again or looks refused, or loses the container's name.
// 4. A preview of a Pod the user left opens a review.
// 5. A write that was sent is forgotten because the user left the Pod.

const REQUEST: DebugContainerRequest = {
	target: { clusterContext: "mock-dev", namespace: "payments", podName: "api-0", podUid: "uid-1" },
	image: "docker.io/library/busybox:1.38.0",
	targetContainer: "app",
	shell: "sh",
	profile: "general",
};

function harness({ hold, failure }: { hold?: "preview" | "execute"; failure?: string } = {}) {
	const executed: object[] = [];
	let release = () => {};
	const held = new Promise<void>((resolve) => (release = resolve));
	const submitted: DebugContainerResult[] = [];
	const refused: string[] = [];
	const session = createDebugContainerSession({
		client: createMockTauriClient({
			preview_debug_container: async ({ request }: { request: DebugContainerRequest }) => {
				if (hold === "preview") await held;
				return previewDebugContainerMock(request);
			},
			execute_debug_container: async (args: { confirmation: { reviewId: string } }) => {
				executed.push({ ...args });
				if (hold === "execute") await held;
				const result = executeDebugContainerMock(args.confirmation.reviewId);
				if (failure) throw new Error(failure);
				return result;
			},
		}),
		onSubmitted: (_, result) => submitted.push(result),
		onRefused: () => refused.push("refused"),
	});
	let view: DebugReview | null = null;
	session.subscribe((next) => (view = next));
	return { session, executed, submitted, refused, release: () => release(), view: (): DebugReview | null => view };
}

afterEach(() => configureDebugContainers("base"));

describe("debug container session", () => {
	test("submits a ready review once, by its ID alone", async () => {
		configureDebugContainers("ready");
		const { session, executed, submitted, view } = harness();
		const reviewing = session.review(REQUEST);
		await session.submit();
		expect(executed).toEqual([]);
		await reviewing;
		const reviewId = view()?.preview?.reviewId;
		await Promise.all([session.submit(), session.submit()]);
		await session.submit();
		expect(executed).toEqual([{ confirmation: { reviewId } }]);
		expect(submitted.map(({ submission }) => submission)).toEqual(["accepted"]);
		expect(view()).toBeNull();
	});

	test.each<DebugContainerMockState>(["changed-after-review", "replaced-after-review", "denied-after-review"])("%s writes nothing and needs a new review", async (change) => {
		configureDebugContainers("ready");
		const { session, executed, submitted, refused, view } = harness();
		await session.review(REQUEST);
		configureDebugContainers(change);
		await session.submit();
		await session.submit();
		expect(view()).toMatchObject({ status: "failed", error: expect.stringMatching(/^Nothing was written\./) });
		expect([executed.length, submitted.length, refused.length, debugContainerSubmissions()]).toEqual([1, 0, 1, 0]);
		await session.review(REQUEST);
		await session.submit();
		expect(submitted).toHaveLength(1);
	});

	test("a refused preview offers nothing to submit", async () => {
		configureDebugContainers("admission-refused");
		const { session, executed, refused, view } = harness();
		await session.review(REQUEST);
		await session.submit();
		expect(view()).toMatchObject({ status: "failed", preview: null, error: expect.stringMatching(/^Admission refused/) });
		expect([executed.length, refused.length]).toEqual([0, 1]);
	});

	test("a lost connection is unconfirmed, names the container and is not sent again", async () => {
		configureDebugContainers("ready");
		const { session, executed, submitted, refused, view } = harness({ failure: "connection reset" });
		await session.review(REQUEST);
		const container = view()?.preview?.container;
		await session.submit();
		await session.submit();
		expect(submitted).toEqual([expect.objectContaining({ container, target: REQUEST.target, submission: "unconfirmed" })]);
		expect([executed.length, refused.length]).toEqual([1, 0]);
	});

	test("a preview that arrives after the user left opens no review", async () => {
		configureDebugContainers("ready");
		const { session, release, view } = harness({ hold: "preview" });
		const reviewing = session.review(REQUEST);
		session.leave();
		release();
		await reviewing;
		expect(view()).toBeNull();
	});

	test("a sent request cannot be dismissed, and is reported after the user left", async () => {
		configureDebugContainers("ready");
		const { session, submitted, release, view } = harness({ hold: "execute" });
		await session.review(REQUEST);
		const sending = session.submit();
		session.close();
		await session.review(REQUEST);
		expect(view()?.status).toBe("submitting");
		session.leave();
		release();
		await sending;
		expect(submitted.map(({ submission }) => submission)).toEqual(["accepted"]);
	});
});
