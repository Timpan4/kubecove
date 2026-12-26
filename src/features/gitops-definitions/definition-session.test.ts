import { beforeEach, describe, expect, test } from "bun:test";
import type { DefinitionPreview, DefinitionRequest, DefinitionReviewRequest, DefinitionStateRequest } from "@/lib/gitops-definitions-types";
import type { PlanSelectedObject } from "@/lib/plans-types";
import {
	gitopsDefinitionPreviewMock, gitopsDefinitionReviewMock, gitopsDefinitionRunMock, gitopsDefinitionStateMock, gitopsDefinitionTemplates,
} from "@/lib/tauri-dev-mock-gitops-definitions";
import { createMockTauriClient } from "@/lib/tauri-runtime";
import { createDefinitionDrafts, draftsIn } from "./definition-drafts";
import { canReview, isPartial, missingGeneration, shownDifference } from "./definition-model";
import { createDefinitionSession, type DefinitionView } from "./definition-session";

// Failure modes (ADR 0051):
// 1. A preview of an earlier draft shows after an edit, or can still be reviewed.
// 2. A review carries another draft or digest than the preview the user read.
// 3. A refused target set leaves the outdated preview in place.
// 4. The connected Argo CD server is used although the user did not choose it.
// 5. A draft shows in another connection, or hides that the live object changed.
// 6. A draft goes to another Argo CD server than the one the user agreed to.
// 7. An incomplete render looks like an exact difference.

const settle = () => new Promise((resolve) => setTimeout(resolve, 0));
const TARGET: PlanSelectedObject = { apiVersion: "argoproj.io/v1alpha1", kind: "ApplicationSet", namespace: "argocd", name: "tenant-previews", uid: "uid-1" };
const FILE = "applicationset-tenant-previews.yaml";
const SCOPE = { context: "mock-dev", workspaceId: "workspace", kubeconfigEnvVar: "KUBECONFIG" };

function harness({ server = null, reviewFails = false }: { server?: string | null; reviewFails?: boolean } = {}) {
	const previews: DefinitionRequest[] = [];
	const reviews: DefinitionReviewRequest[] = [];
	const held: Array<() => void> = [];
	const state = { hold: false, version: "41", server };
	const client = createMockTauriClient({
		get_gitops_definition: async ({ request }: { request: DefinitionStateRequest }) => ({ ...gitopsDefinitionStateMock(request.target), resourceVersion: state.version }),
		preview_gitops_definition: async ({ request }: { request: DefinitionRequest }): Promise<DefinitionPreview> => {
			previews.push(request);
			const answer = { ...gitopsDefinitionPreviewMock("change:ApplicationSet", "base"), targetDigest: `digest-${previews.length}` };
			if (state.hold) await new Promise<void>((resolve) => held.push(resolve));
			return answer;
		},
		review_gitops_definition: async ({ request }: { request: DefinitionReviewRequest }) => {
			reviews.push(request);
			if (reviewFails) throw { kind: "validation", message: "The affected objects changed since the preview." };
			return gitopsDefinitionReviewMock("change:ApplicationSet", "base");
		},
		cancel_backend_requests: async () => ({ cancelled: 0 }),
	});
	const drafts = createDefinitionDrafts();
	const make = () => {
		const session = createDefinitionSession({ client, scope: SCOPE, drafts, serverConnection: () => state.server });
		const seen: DefinitionView[] = [];
		session.subscribe((next) => { if (next) seen.push(next); });
		const view = () => {
			const last = seen.at(-1);
			if (!last) throw new Error("The session has no view.");
			return last;
		};
		return { session, view, edit: (from: string, to: string) => session.edit(FILE, (view().draft?.files[0]?.content ?? "").replace(from, to)) };
	};
	return { ...make(), make, drafts, previews, reviews, state, release: () => held.splice(0).forEach((resolve) => { resolve(); }) };
}

let h: ReturnType<typeof harness>;
beforeEach(async () => {
	h = harness();
	await h.session.open({ target: TARGET });
});

describe("definition session", () => {
	test("an edit drops the preview and its late answer", async () => {
		h.edit("tenant-a", "tenant-c");
		await h.session.preview();
		expect(h.view().preview).not.toBeNull();
		h.edit("tenant-c", "tenant-d");
		expect(h.view().preview).toBeNull();
		expect(h.session.reviewRead()).toBeNull();

		h.state.hold = true;
		const pending = h.session.preview();
		await settle();
		h.edit("tenant-d", "tenant-e");
		h.release();
		await pending;
		expect(h.view()).toMatchObject({ preview: null, previewing: false });
	});

	test("the review carries the previewed draft and digest", async () => {
		h.edit("tenant-a", "tenant-c");
		await h.session.preview();
		await h.session.reviewRead()?.();
		const [definition] = h.previews;
		if (!definition) throw new Error("No preview was read.");
		expect(h.reviews).toEqual([{ definition, targetDigest: "digest-1" }]);
		expect(definition.intent).toMatchObject({ action: "change", files: [{ path: FILE }] });
	});

	test("a changed target set removes the preview it refutes", async () => {
		h = harness({ reviewFails: true });
		await h.session.open({ target: TARGET });
		h.edit("tenant-a", "tenant-c");
		await h.session.preview();
		await expect(h.session.reviewRead()?.()).rejects.toMatchObject({ kind: "validation" });
		expect(h.view()).toMatchObject({ preview: null, previewError: "The affected objects changed since the preview." });
	});

	test("the connected server is used only when it was chosen", async () => {
		h = harness({ server: "profile-1" });
		await h.session.open({ target: TARGET });
		await h.session.preview();
		expect(h.previews[0]).not.toHaveProperty("argoConnectionId");
		h.session.setServer(true);
		expect(h.view().preview).toBeNull();
		await h.session.preview();
		expect(h.previews[1]).toMatchObject({ argoConnectionId: "profile-1", workspaceId: "workspace" });
	});

	for (const next of ["profile-2", null]) test(`a change of the connected server to ${next ?? "none"} turns the choice off`, async () => {
		const serverOf = (request: DefinitionRequest | undefined) => request?.argoConnectionId;
		h = harness({ server: "profile-1" });
		await h.session.open({ target: TARGET });
		h.session.setServer(true);
		await h.session.preview();
		expect(serverOf(h.previews[0])).toBe("profile-1");

		// No event yet: nothing may leave for the new server.
		h.state.server = next;
		expect(h.session.reviewRead()).toBeNull();
		expect(h.view()).toMatchObject({ useServer: false, preview: null });
		await h.session.preview();
		expect(serverOf(h.previews[1])).toBeUndefined();

		// The dialog subscribes again when the connection changes.
		h.state.server = "profile-1";
		h.session.setServer(true);
		await h.session.preview();
		h.state.server = next;
		h.session.subscribe(() => {});
		expect(h.view()).toMatchObject({ useServer: false, preview: null });

		// The first server coming back is not a new agreement.
		h.state.server = "profile-1";
		await h.session.preview();
		expect(serverOf(h.previews.at(-1))).toBeUndefined();
		expect(h.reviews).toEqual([]);
	});

	test("the review sends the previewed request, whatever the connection is by then", async () => {
		h = harness({ server: "profile-1" });
		await h.session.open({ target: TARGET });
		h.session.setServer(true);
		await h.session.preview();
		const review = h.session.reviewRead();
		if (!review) throw new Error("The preview has no review.");
		h.state.server = "profile-2";
		await review();
		const [definition] = h.previews;
		if (!definition) throw new Error("No preview was read.");
		expect(definition.argoConnectionId).toBe("profile-1");
		expect(h.reviews).toEqual([{ definition, targetDigest: "digest-1" }]);
	});

	test("a retirement needs a chosen way", async () => {
		h.session.retire({ mode: null });
		await h.session.preview();
		expect(h.previews).toEqual([]);
		h.session.retire({ mode: "orphan" });
		await h.session.preview();
		expect(h.previews[0]?.intent).toEqual({ action: "retire", target: TARGET, mode: "orphan" });
	});

	test("a kept draft is found again and says that the live object changed", async () => {
		h.edit("tenant-a", "tenant-c");
		h.session.close();
		h.state.version = "42";
		const again = h.make();
		await again.session.open({ target: TARGET });
		expect(again.view().liveChanged).toBe(true);
		expect(again.view().draft?.files[0]?.content).toContain("tenant-c");
		const other = h.make();
		await other.session.open({ target: { ...TARGET, uid: "uid-2" } });
		expect(other.view().draft?.files[0]?.content).toContain("tenant-a");
	});

	test("a draft is listed only in its own connection and only while it differs", () => {
		let all: Parameters<typeof draftsIn>[0] = [];
		h.drafts.subscribe((next) => { all = next; });
		h.edit("tenant-a", "tenant-c");
		expect(draftsIn(all, SCOPE)).toHaveLength(1);
		for (const change of [{ context: "mock-prod" }, { kubeconfigEnvVar: "OTHER" }, { workspaceId: "other" }]) expect(draftsIn(all, { ...SCOPE, ...change })).toHaveLength(0);
		h.edit("tenant-c", "tenant-a");
		expect(all).toHaveLength(0);
	});

	test("only a run that applied everything ends the draft", async () => {
		const [, template] = gitopsDefinitionTemplates;
		if (!template) throw new Error("The template is missing.");
		await h.session.open({ template });
		h.session.edit("applicationset.yaml", "kind: ApplicationSet\n");
		const reviewed = gitopsDefinitionReviewMock("retire:ApplicationSet:orphan", "base");
		h.session.finished(gitopsDefinitionRunMock(reviewed, "partial-failure"));
		h.session.finished(gitopsDefinitionRunMock(reviewed, "lost-answer"));
		expect(h.view().done).toBe(false);
		h.session.finished(gitopsDefinitionRunMock(reviewed, "base"));
		expect(h.view().done).toBe(true);
	});
});

describe("an incomplete render", () => {
	const complete = gitopsDefinitionPreviewMock("change:ApplicationSet", "base");
	const partial = gitopsDefinitionPreviewMock("change:GitRepository", "partial");

	test("is partial for each way something can be missing", () => {
		expect(isPartial(complete)).toBe(false);
		expect(isPartial(partial)).toBe(true);
		expect(isPartial({ ...complete, targetsComplete: false })).toBe(true);
		const retire = gitopsDefinitionPreviewMock("retire:ApplicationSet:orphan", "base");
		expect(isPartial(retire)).toBe(false);
		const { retirement } = retire;
		if (!retirement) throw new Error("The mock has no retirement.");
		expect(isPartial({ ...retire, retirement: { ...retirement, outcomes: retirement.outcomes.map((outcome) => ({ ...outcome, complete: false })) } })).toBe(true);
	});

	test("a generator that needs the server is a reason, not an empty set", () => {
		const unknown = { ...complete, targets: [], generation: { evaluator: "needsServer", message: "The git generator needs a connected Argo CD server." } } as const satisfies DefinitionPreview;
		expect(missingGeneration(unknown)).toBe("The git generator needs a connected Argo CD server.");
		expect(isPartial(unknown)).toBe(true);
		expect(missingGeneration(gitopsDefinitionPreviewMock("change:ApplicationSet", "base"))).toBeNull();
	});

	test("never shows a patch as exact", () => {
		const [difference] = complete.differences;
		if (!difference) throw new Error("The mock has no difference.");
		expect(shownDifference({ ...difference, withheldReason: "Not fetched." }, complete)).toEqual({ kind: "withheld", reason: "Not fetched." });
		expect(shownDifference({ basis: "localRender", object: difference.object }, complete).kind).toBe("withheld");
		expect(shownDifference(difference, complete)).toMatchObject({ kind: "patch", incomplete: false });
		expect(shownDifference(difference, { partial: [{ kind: "missingSubstitution", message: "x", object: difference.object }] })).toMatchObject({ incomplete: true });
	});

	test("an error or a stated reason rules out the review", () => {
		expect(canReview(complete)).toBe(true);
		expect(canReview({ ...complete, directBlockedReason: "No." })).toBe(false);
		expect(canReview({ ...complete, issues: [{ severity: "error", message: "No." }] })).toBe(false);
	});
});
