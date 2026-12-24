import { afterEach, describe, expect, setSystemTime, test } from "bun:test";
import { QueryClient } from "@tanstack/svelte-query";
import { get } from "svelte/store";
import { ARGO_RECOVERY_REVISION, argoRecordedSyncFixture } from "@/lib/tauri-dev-mock-argo-recovery";
import { createMockTauriClient } from "@/lib/tauri-runtime";
import type { RecoveryRequest } from "@/lib/recovery-types";
import type { ArgoApplicationInspector, ArgoOperationPreflight, ArgoOperationRequest } from "@/lib/types";
import { argoReviewFacts, createArgoReviewGate } from "./argo-operation-review";
import { argoOperationFor, argoTrackingKey, createArgoOperationTracker } from "./argo-operation-tracker";
import { argoRecoveryPlan, argoSubmissionUnconfirmed } from "./argo-recovery";
import { createRecoveryTracker, recoveryFor } from "./recovery/recovery-tracker";

const application = { name: "shop", namespace: "argocd", context: "dev", workspaceId: "workspace", uid: "uid" };
const key = argoTrackingKey(application);
const request = (action: ArgoOperationRequest["action"]): ArgoOperationRequest => ({ application, clusterContext: "dev", transport: "connected", action, resources: [] });

function inspector(phase: string, startedAt: string): ArgoApplicationInspector {
	return { application, status: {}, history: [], resources: [], comparisons: [], conditions: [], operationState: { phase, startedAt }, connected: true, transport: "connected", provenance: "test" };
}

const SYNC_PAYLOAD = { revision: "main", syncOptions: { items: ["ServerSideApply=true"] } };

let cleanup: () => void = () => {};
afterEach(() => {
	cleanup();
	setSystemTime();
});
/** A read from here on starts late enough to show that an unanswered submission was not stored. */
const waitOutSubmission = () => setSystemTime(new Date(Date.now() + 15_000));

/** A tracker whose Application is `live`, with the outcome of the one submission in `submit`. */
function tracked(initial: ArgoApplicationInspector, submit: () => ArgoApplicationInspector | undefined, options: { snapshot?: boolean; accepted?: () => boolean } = {}) {
	let live = initial;
	let submissions = 0;
	const reports: RecoveryRequest[] = [];
	const client = createMockTauriClient({
		get_argo_application_inspector: () => live,
		preflight_argo_operation: (args: { request: ArgoOperationRequest }) => ({ allowed: true, transport: "connected", action: args.request.action, sessionId: "review", expiresAt: 1, reviewedRequest: { ...args.request, syncPayload: SYNC_PAYLOAD } }),
		run_argo_operation: () => {
			submissions += 1;
			live = submit() ?? live;
			return { accepted: true };
		},
		get_recovery_snapshot: () => {
			if (options.snapshot === false) throw { kind: "forbidden", message: "applications get forbidden" };
			return { operation: { id: "before" } };
		},
		get_recovery_report: (args: { request: RecoveryRequest }) => {
			reports.push(args.request);
			const state = options.accepted?.() ? "confirmed" : "unknown";
			return { verdict: "inProgress", summary: "", stages: [{ kind: "accepted", state, message: "", evidence: [{ basis: "controllerReport", object: { cluster: "dev", apiVersion: "argoproj.io/v1alpha1", kind: "Application", name: "shop" }, field: "status.operationState" }] }], workloads: [], gaps: [] };
		},
		cancel_backend_requests: () => true,
	});
	const recovery = createRecoveryTracker(client);
	const tracker = createArgoOperationTracker(new QueryClient(), client, recovery);
	const stops = [tracker.activate(application), recovery.activate()];
	cleanup = () => {
		for (const stop of stops) stop();
	};
	const appear = (next: ArgoApplicationInspector) => {
		live = next;
	};
	return { tracker, recovery, reports, appear, submissions: () => submissions, state: () => get(tracker).get(key), settle: () => Bun.sleep(5) };
}

const lost = () => {
	throw { kind: "transport", message: "The operation was sent, but its result is unconfirmed." };
};

describe("operations on what Argo CD runs or recorded", () => {
	test("only terminate is submitted while an operation runs, and its end is success", async () => {
		const { tracker, state, submissions } = tracked(inspector("Running", "one"), () => inspector("Failed", "one"));
		await tracker.run(request("sync"));
		expect(submissions()).toBe(0);
		await tracker.run(request("terminate"));
		expect(submissions()).toBe(1);
		expect(state()).toMatchObject({ phase: "succeeded", busy: false, message: "Argo CD ended the operation. Resources it already applied may remain." });
	});

	test("a cancelled terminate review leaves the running sync tracked", async () => {
		const { tracker, state } = tracked(inspector("Succeeded", "one"), () => inspector("Running", "two"));
		await tracker.run(request("sync"));
		await tracker.run(request("terminate"), { confirm: async () => false });
		expect(state()).toMatchObject({ phase: "pending", busy: true, request: { action: "sync" } });
	});

	test("an operation that succeeded first is not reported as terminated", async () => {
		const { tracker, state } = tracked(inspector("Running", "one"), () => inspector("Succeeded", "one"));
		await tracker.run(request("terminate"));
		expect(state()).toMatchObject({ phase: "succeeded", message: "The operation succeeded before it was terminated, so what it applied remains." });
	});

	test("a refused termination keeps following the running sync and says why until it ends", async () => {
		const { tracker, appear, submissions, state } = tracked(inspector("Failed", "one"), () => inspector("Running", "two"));
		await tracker.run(request("sync"));
		await tracker.run(request("terminate"), { confirm: async () => { throw new Error("review expired"); } });
		const following = { phase: "pending", busy: true, request: { action: "sync" }, error: "review expired" };
		expect(state()).toMatchObject(following);
		await tracker.observe(key);
		expect(state()).toMatchObject(following);
		await tracker.run(request("sync"));
		expect(submissions()).toBe(1);
		appear(inspector("Succeeded", "two"));
		await tracker.observe(key);
		expect(state()).toMatchObject({ phase: "succeeded", busy: false, error: null });
	});

	test("a lost termination says that the operation still runs", async () => {
		const { tracker, recovery, state, settle } = tracked(inspector("Running", "one"), lost);
		await tracker.run(request("terminate"));
		await settle();
		waitOutSubmission();
		await tracker.observe(key);
		expect(recovery.blocks(key)).toBe(false);
		expect(state()).toMatchObject({ phase: "unconfirmed", error: "Argo CD still runs the operation. Review again before you submit another." });
	});

	test("a baseline that can no longer be read returns to the review without a write", async () => {
		const options = { snapshot: true };
		const { tracker, recovery, submissions, state } = tracked(inspector("Failed", "one"), () => undefined, options);
		const asked: (string | null)[] = [];
		const answers = [true, false];
		const confirm = async (_review: ArgoOperationPreflight, error: string | null) => {
			asked.push(error);
			options.snapshot = false;
			return answers.shift() ?? true;
		};
		await tracker.run(request("resourceAction"), { confirm });
		expect(asked).toEqual([null, "applications get forbidden"]);
		expect(submissions()).toBe(0);
		expect(state()).toBeUndefined();
		// Confirming again submits it once, without a result to follow.
		options.snapshot = true;
		await tracker.run(request("resourceAction"), { confirm });
		expect(asked).toEqual([null, "applications get forbidden", null, "applications get forbidden"]);
		expect(submissions()).toBe(1);
		expect(get(recovery).size).toBe(0);
	});

	test("an accepted resource action does not wait for an operation", async () => {
		const { tracker, state } = tracked(inspector("Succeeded", "one"), () => undefined);
		await tracker.run(request("resourceAction"));
		expect(state()).toMatchObject({ phase: "succeeded", busy: false, message: "Argo CD accepted the resource action." });
	});

	test("a lost answer is followed, blocks a new review for 15 seconds, and is never sent again", async () => {
		const { tracker, recovery, reports, submissions, state, settle } = tracked(inspector("Failed", "one"), lost);
		await tracker.run(request("retry"));
		expect(state()).toMatchObject({ phase: "unconfirmed", busy: false });
		expect(recovery.blocks(key)).toBe(true);
		await settle();
		expect(reports[0]).toMatchObject({ snapshot: { operation: { id: "before" } }, submissionUnconfirmed: true, reviewedSync: SYNC_PAYLOAD });
		// The write can still arrive after these reads.
		await tracker.observe(key);
		expect(recovery.blocks(key)).toBe(true);
		await tracker.run(request("retry"));
		expect(submissions()).toBe(1);
		waitOutSubmission();
		await tracker.observe(key);
		expect(get(recovery).get(key)).toMatchObject({ blocking: false, unconfirmed: "The operation was sent, but its result is unconfirmed." });
		expect(state()).toMatchObject({ phase: "unconfirmed", busy: false, error: "Argo CD reports no new operation. Review again before you submit another." });
		expect(submissions()).toBe(1);
	});

	test("a running operation can be ended while a lost sync blocks everything else", async () => {
		let answer: () => ArgoApplicationInspector | undefined = lost;
		const { tracker, recovery, appear, submissions, state, settle } = tracked(inspector("Failed", "one"), () => answer());
		await tracker.run(request("sync"));
		await settle();
		appear(inspector("Running", "two"));
		// Backing out of the review, or a refused one, leaves the lost sync as it was.
		await tracker.run(request("terminate"), { confirm: async () => false });
		await tracker.run(request("terminate"), { confirm: async () => { throw new Error("review expired"); } });
		expect(state()).toMatchObject({ phase: "unconfirmed", request: { action: "sync" }, error: "review expired" });
		await tracker.run(request("sync"));
		expect(submissions()).toBe(1);
		await tracker.run(request("terminate"));
		expect(submissions()).toBe(2);
		// A termination that got no answer blocks the next one.
		expect(state()).toMatchObject({ phase: "unconfirmed", request: { action: "terminate" } });
		expect(recovery.blockedBy(key)).toBe("argoTerminate");
		answer = () => undefined;
		await tracker.run(request("terminate"));
		expect(submissions()).toBe(2);
	});

	test("someone else's sync never confirms a lost one", async () => {
		const { tracker, recovery, appear, state, settle } = tracked(inspector("Failed", "one"), lost);
		await tracker.run(request("sync"));
		await settle();
		waitOutSubmission();
		appear(inspector("Running", "theirs"));
		await tracker.observe(key);
		// It can still be this request, so a second one could collide with it.
		expect(recovery.blocks(key)).toBe(true);
		appear(inspector("Succeeded", "theirs"));
		await tracker.observe(key);
		expect(state()).toMatchObject({ phase: "unconfirmed", error: "Argo CD reports a new operation, but KubeCove cannot tell whether it is this one. Check its result before you submit another." });
		expect(get(recovery).get(key)).toMatchObject({ blocking: false, unconfirmed: "The operation was sent, but its result is unconfirmed." });
	});

	test("an older result makes way for an operation that is not followed", async () => {
		const options = { snapshot: true };
		let answer: () => undefined = () => undefined;
		const { tracker, recovery, reports, settle } = tracked(inspector("Failed", "one"), () => answer(), options);
		const follow = async () => {
			options.snapshot = true;
			answer = () => undefined;
			await tracker.run(request("resourceAction"));
			await settle();
			expect(get(recovery).has(key)).toBe(true);
		};
		await follow();
		expect(reports[0]?.submissionUnconfirmed).toBeUndefined();
		expect(reports[0]?.reviewedSync).toBeUndefined();
		options.snapshot = false;
		await tracker.run(request("resourceAction"));
		expect(get(recovery).has(key)).toBe(false);
		await follow();
		options.snapshot = false;
		answer = lost;
		await tracker.run(request("resourceAction"));
		expect(get(recovery).has(key)).toBe(false);
	});

	test("a refresh removes the result of an older operation", async () => {
		const { tracker, recovery, settle } = tracked(inspector("Failed", "one"), () => undefined);
		await tracker.run(request("resourceAction"));
		await settle();
		await tracker.run(request("refresh"));
		expect(get(recovery).has(key)).toBe(false);
	});

	test("a replaced Application shows no result of the earlier one", async () => {
		const { tracker, recovery, state, settle } = tracked(inspector("Failed", "one"), () => undefined);
		await tracker.run(request("resourceAction"));
		await settle();
		const followed = get(recovery).get(key);
		expect(recoveryFor(followed, "uid")).toBe(followed);
		expect(recoveryFor(followed, "recreated")).toBeUndefined();
		expect(argoOperationFor(state(), "uid")).toBe(state());
		expect(argoOperationFor(state(), "recreated")).toBeUndefined();
	});

	test("no earlier result shows on a replacement, except that it was replaced", async () => {
		const { tracker, appear, state } = tracked(inspector("Failed", "one"), lost, { snapshot: false });
		await tracker.run(request("retry"));
		waitOutSubmission();
		await tracker.observe(key);
		expect(state()).toMatchObject({ phase: "unconfirmed", busy: false });
		expect(argoOperationFor(state(), "recreated")).toBeUndefined();
		appear({ ...inspector("Failed", "one"), application: { ...application, uid: "recreated" } });
		await tracker.observe(key);
		expect(argoOperationFor(state(), "recreated")).toMatchObject({ replaced: true, error: "Application was replaced. The previous operation's outcome is unknown." });
	});

	test("closing the detail during authorization leaves the Application free", async () => {
		const { tracker, submissions, state } = tracked(inspector("Failed", "one"), () => undefined);
		const shown: (ArgoOperationPreflight | null)[] = [];
		const gate = createArgoReviewGate((review) => shown.push(review));
		const running = tracker.run(request("resourceAction"), { confirm: gate.ask });
		expect(state()).toMatchObject({ phase: "authorizing", busy: true });
		gate.close();
		await running;
		expect(shown.every((review) => review === null)).toBe(true);
		expect(state()).toBeUndefined();
		await tracker.run(request("resourceAction"));
		expect(submissions()).toBe(1);
	});

	test("a report that shows the stored operation ends the unconfirmed state", async () => {
		const { tracker, recovery, state, settle } = tracked(inspector("Failed", "one"), lost, { accepted: () => true });
		await tracker.run(request("retry"));
		await settle();
		expect(get(recovery).get(key)?.unconfirmed).toBeNull();
		expect(state()).toMatchObject({ phase: "pending", busy: true, error: null });
	});

	test("a lost sync that is confirmed behind an open terminate review is followed afterwards", async () => {
		let accepted = false;
		const { tracker, recovery, appear, state, settle } = tracked(inspector("Failed", "one"), lost, { accepted: () => accepted });
		await tracker.run(request("sync"));
		await settle();
		appear(inspector("Running", "two"));
		await tracker.run(request("terminate"), { confirm: async () => {
			accepted = true;
			await recovery.check(key);
			return false;
		} });
		await settle();
		expect(state()).toMatchObject({ phase: "pending", busy: true, error: null, request: { action: "sync" } });
	});

	test("a read error goes away with the next read and keeps why the answer was lost", async () => {
		const { tracker, appear, state } = tracked(inspector("Failed", "one"), lost, { snapshot: false });
		await tracker.run(request("retry"));
		const reason = "The operation was sent, but its result is unconfirmed.";
		// SAFETY: an answer without a body makes the read fail, which is what this test needs.
		appear(undefined as never);
		await tracker.observe(key);
		expect(state()?.error).toStartWith(`${reason} The current state could not be read.`);
		appear(inspector("Running", "two"));
		waitOutSubmission();
		await tracker.observe(key);
		expect(state()).toMatchObject({ phase: "unconfirmed", busy: true, error: reason });
	});

	test("without a baseline the review says so, and a lost answer waits for a late enough read", async () => {
		const { tracker, recovery, state, submissions } = tracked(inspector("Failed", "one"), lost, { snapshot: false });
		const errors: (string | null)[] = [];
		await tracker.run(request("retry"), { confirm: async (_review, error) => Boolean(errors.push(error)) });
		expect(errors).toEqual(["applications get forbidden"]);
		expect(get(recovery).size).toBe(0);
		expect(state()).toMatchObject({ phase: "unconfirmed", busy: true });
		await tracker.run(request("retry"));
		expect(submissions()).toBe(1);
		await tracker.observe(key);
		expect(state()).toMatchObject({ phase: "unconfirmed", busy: true });
		waitOutSubmission();
		await tracker.observe(key);
		expect(state()).toMatchObject({ phase: "unconfirmed", busy: false });
	});
});

test("only an answer from the backend or Argo CD makes a failed submission definite", () => {
	for (const kind of [undefined, "transport", "network", "cancelled"]) expect(argoSubmissionUnconfirmed(kind)).toBe(true);
	for (const kind of ["argoOperationUnavailable", "argoApi", "argoConnection", "forbidden"]) expect(argoSubmissionUnconfirmed(kind)).toBe(false);
});

test("a recovery plan compares commits only, and a refresh has none", () => {
	const review = (action: ArgoOperationRequest["action"], patch: Partial<ArgoOperationPreflight> & { revision?: string } = {}): ArgoOperationPreflight => ({
		allowed: true, transport: "connected", action, reviewedRequest: { ...request(action), revision: patch.revision }, ...patch,
	});
	const before = inspector("Failed", "one");
	const revisions = (preflight: ArgoOperationPreflight) => argoRecoveryPlan(preflight, before)?.intendedRevisions;
	expect(argoRecoveryPlan(review("refresh"), before)).toBeNull();
	expect(revisions(review("sync", { revision: "main" }))).toEqual([]);
	expect(revisions(review("retry", { revision: ARGO_RECOVERY_REVISION }))).toEqual([ARGO_RECOVERY_REVISION]);
	expect(revisions(review("retry", { recordedSync: { ...argoRecordedSyncFixture, revisions: [ARGO_RECOVERY_REVISION, "1.2.0"] } }))).toEqual([ARGO_RECOVERY_REVISION, ""]);
});

test("a retry review names several revisions and selected resources", () => {
	const recordedSync = { ...argoRecordedSyncFixture, revision: undefined, revisions: ["a1", "b2"], message: undefined, resources: [{ kind: "Deployment", namespace: "shop", name: "web" }] };
	const facts = argoReviewFacts({ allowed: true, transport: "connected", action: "retry", recordedSync })?.facts.map(({ label, value }) => `${label}: ${value}`);
	expect(facts).toContain("Revision: a1, b2");
	expect(facts).toContain("Resources: Deployment shop/web");
	expect(facts?.some((fact) => fact.startsWith("Message"))).toBe(false);
});
