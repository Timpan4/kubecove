import { messageFromError } from "@/lib/error-redaction";
import { createFiniteReadRequest } from "@/lib/finite-read-lifecycle";
import type { DefinitionPreview, DefinitionRequest, DefinitionRetirementMode, DefinitionTemplate } from "@/lib/gitops-definitions-types";
import type { PlanInputFile, PlanPreview, PlanRun, PlanSelectedObject } from "@/lib/plans-types";
import { cancelBackendRequests, isAppError, type TauriClient } from "@/lib/tauri";
import { getGitopsDefinition, previewGitopsDefinition, reviewGitopsDefinition } from "@/lib/tauri-gitops-definitions";
import { type DefinitionDraft, type DefinitionDrafts, type DefinitionScope, newDraftId } from "./definition-drafts";

// ADR 0051: a draft is local, a preview is read-only, and only a preview of exactly this draft can go
// into a review. Every edit therefore drops the preview, and late answers are dropped with it.

export interface DefinitionView {
	draft: DefinitionDraft | null;
	loading: boolean;
	loadError: string | null;
	/** The live object has another version than the one this draft started from. */
	liveChanged: boolean;
	/** Set while the user retires the object. `mode` is null until one way is chosen. */
	retirement: { mode: DefinitionRetirementMode | null } | null;
	useServer: boolean;
	previewing: boolean;
	preview: DefinitionPreview | null;
	previewError: string | null;
	/** The last preview's issues and the files they are about. They outlive an edit of another field. */
	checked: { files: readonly PlanInputFile[]; issues: DefinitionPreview["issues"] } | null;
	/** The reviewed change was applied in full, so nothing is left to do here. */
	done: boolean;
}

export type DefinitionStart = { template: DefinitionTemplate } | { target: PlanSelectedObject } | { draftId: string };

const EMPTY: DefinitionView = {
	draft: null, loading: false, loadError: null, liveChanged: false, retirement: null, useServer: false,
	previewing: false, preview: null, previewError: null, checked: null, done: false,
};

export function createDefinitionSession({ client, scope, drafts, serverConnection = () => null }: {
	client: TauriClient;
	scope: DefinitionScope;
	drafts: DefinitionDrafts;
	/** A connected Argo CD server that may run the generators, or null. */
	serverConnection?: () => string | null;
}) {
	const listeners = new Set<(view: DefinitionView) => void>();
	const cancelScope = createFiniteReadRequest("gitops-definition", "gitops-definition").requestId;
	let view = EMPTY;
	let start: DefinitionStart | null = null;
	/** Changes with every edit, so an answer about an earlier draft finds another number. */
	let generation = 0;
	let reading = false;
	/** The server that was connected when the user agreed to send it the draft. */
	let agreed: string | null = null;
	/** What the shown preview is about. The review asks for exactly this. */
	let previewed: DefinitionRequest | null = null;

	function update(change: Partial<DefinitionView>) {
		view = { ...view, ...change };
		for (const listener of listeners) listener(view);
	}
	function cancel() {
		generation += 1;
		if (reading) void cancelBackendRequests(client, cancelScope).catch(() => {});
		reading = false;
	}
	/** The preview is about something else now. */
	function invalidate(change: Partial<DefinitionView> = {}) {
		cancel();
		update({ preview: null, previewing: false, previewError: null, ...change });
	}
	/** Another server, or none, turns the choice off. The user agreed only to the one that was connected. */
	function checkServer() {
		// Read on every call, because the effect that subscribes tracks it.
		const connected = serverConnection();
		if (!view.useServer || connected === agreed) return;
		agreed = null;
		invalidate({ useServer: false });
	}
	async function read<Answer>(run: (cancellable: { cancelScope: string; requestId: string }) => Promise<Answer>): Promise<{ answer: Answer } | { error: unknown } | null> {
		cancel();
		const own = generation;
		reading = true;
		try {
			const answer = await run(createFiniteReadRequest(cancelScope, "gitops-definition"));
			return own === generation ? { answer } : null;
		} catch (error) {
			return own === generation ? { error } : null;
		} finally {
			if (own === generation) reading = false;
		}
	}

	async function load(target: PlanSelectedObject, stored: DefinitionDraft | undefined) {
		update({ ...EMPTY, loading: true });
		const result = await read(() => getGitopsDefinition(client, { clusterContext: scope.context, target, kubeconfigEnvVar: scope.kubeconfigEnvVar }));
		if (!result) return;
		if ("error" in result) {
			update({ loading: false, loadError: messageFromError(result.error) });
			return;
		}
		const { provider, resourceVersion, route, files, unsupportedReason } = result.answer;
		const fresh: DefinitionDraft = { id: newDraftId(), scope, provider, target, resourceVersion, route, unsupportedReason, original: files, files };
		update({
			loading: false,
			draft: stored ? { ...stored, route, unsupportedReason } : fresh,
			liveChanged: stored !== undefined && stored.resourceVersion !== resourceVersion,
		});
	}

	function request(): DefinitionRequest | null {
		checkServer();
		const { draft, retirement, useServer } = view;
		if (!draft) return null;
		const server = useServer ? agreed : null;
		const common = {
			clusterContext: scope.context, kubeconfigEnvVar: scope.kubeconfigEnvVar,
			...(server && { argoConnectionId: server, workspaceId: scope.workspaceId }),
		};
		if (!retirement) return { ...common, intent: { action: "change", files: draft.files.map((file) => ({ ...file })) } };
		return draft.target && retirement.mode ? { ...common, intent: { action: "retire", target: draft.target, mode: retirement.mode } } : null;
	}

	async function open(from: DefinitionStart) {
		start = from;
		if ("template" in from) {
			const { provider, files } = from.template;
			cancel();
			update({ ...EMPTY, draft: { id: newDraftId(), scope, provider, target: null, original: files, files } });
			return;
		}
		const stored = "draftId" in from ? drafts.get(from.draftId) : drafts.find(scope, from.target);
		const target = "target" in from ? from.target : stored?.target;
		if (target) await load(target, stored);
		else {
			cancel();
			update({ ...EMPTY, draft: stored ?? null, loadError: stored ? null : "This draft is no longer open." });
		}
	}

	return {
		/** Subscribe in an effect. A changed server connection then runs it again, which turns the choice off. */
		subscribe(listener: (view: DefinitionView) => void): () => void {
			checkServer();
			listeners.add(listener);
			listener(view);
			return () => void listeners.delete(listener);
		},
		open,
		async reload() {
			if (start) await open(start);
		},
		edit(path: string, content: string) {
			const { draft } = view;
			if (!draft || draft.files.find((file) => file.path === path)?.content === content) return;
			const next = { ...draft, files: draft.files.map((file) => (file.path === path ? { ...file, content } : file)) };
			drafts.keep(next);
			invalidate({ draft: next, done: false });
		},
		/** Back to the start of the draft. */
		restore() {
			const { draft } = view;
			if (!draft) return;
			drafts.discard(draft.id);
			invalidate({ draft: { ...draft, files: draft.original }, checked: null, liveChanged: false });
		},
		retire(retirement: DefinitionView["retirement"]) {
			invalidate({ retirement });
		},
		setServer(useServer: boolean) {
			agreed = useServer && scope.workspaceId ? serverConnection() : null;
			invalidate({ useServer: agreed !== null });
		},
		async preview() {
			const asked = request();
			const files = view.draft?.files;
			if (!asked || !files) return;
			invalidate({ previewing: true });
			const result = await read((cancellable) => previewGitopsDefinition(client, asked, cancellable));
			if (!result) return;
			if ("error" in result) update({ previewing: false, previewError: messageFromError(result.error) });
			else {
				previewed = asked;
				update({ previewing: false, preview: result.answer, checked: { files, issues: result.answer.issues } });
			}
		},
		/** Reads the review of the shown preview, for the shared Plan session. Null without a preview. */
		reviewRead(): (() => Promise<PlanPreview>) | null {
			checkServer();
			const { preview } = view;
			const definition = previewed;
			if (!preview || !definition) return null;
			return async () => {
				try {
					const answer = await reviewGitopsDefinition(client, { definition, targetDigest: preview.targetDigest }, createFiniteReadRequest(cancelScope, "gitops-definition-review"));
					return answer.plan;
				} catch (cause) {
					// The backend found another state than the preview shows, so the preview is wrong now.
					if (view.preview === preview && isAppError(cause) && cause.kind === "validation") invalidate({ previewError: messageFromError(cause) });
					throw cause;
				}
			};
		},
		/** The review is used, and the preview describes the state before the run. */
		started() {
			invalidate();
		},
		finished({ state, items }: PlanRun) {
			const complete = state === "completed" && items.every((item) => item.state === "applied" || item.state === "unchanged");
			if (!complete || !view.draft) return;
			drafts.discard(view.draft.id);
			update({ done: true });
		},
		close() {
			reading = true;
			cancel();
			listeners.clear();
		},
	};
}

export type DefinitionSession = ReturnType<typeof createDefinitionSession>;
