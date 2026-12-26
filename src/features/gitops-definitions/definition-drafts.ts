import type { DeliveryProvider } from "@/lib/delivery-types";
import type { DefinitionRoute } from "@/lib/gitops-definitions-types";
import type { PlanInputFile, PlanSelectedObject } from "@/lib/plans-types";
import { onSessionEnd } from "@/lib/session-end";
import { draftTitle } from "./definition-form";
import { objectTitle } from "./definition-model";

/** The connection a draft belongs to. A draft is never offered in another one. */
export interface DefinitionScope {
	context: string;
	kubeconfigEnvVar?: string;
	workspaceId?: string;
}

export interface DefinitionDraft {
	id: string;
	scope: DefinitionScope;
	provider: DeliveryProvider;
	/** Null for a new definition. */
	target: PlanSelectedObject | null;
	/** The live version the draft started from. */
	resourceVersion?: string;
	route?: DefinitionRoute;
	unsupportedReason?: string;
	original: readonly PlanInputFile[];
	files: readonly PlanInputFile[];
}

const scopeKey = ({ workspaceId, context, kubeconfigEnvVar }: DefinitionScope) => JSON.stringify([workspaceId ?? "", context, kubeconfigEnvVar ?? ""]);
const sameTarget = (a: PlanSelectedObject | null, b: PlanSelectedObject) =>
	a !== null && a.uid === b.uid && a.apiVersion === b.apiVersion && a.kind === b.kind && a.namespace === b.namespace && a.name === b.name;

export const isEdited = ({ original, files }: DefinitionDraft) => files.some(({ content }, index) => content !== original[index]?.content);
export const titleOf = ({ target, files }: DefinitionDraft) => (target ? objectTitle(target) : draftTitle(files) ?? "New definition");

let sequence = 0;
export const newDraftId = () => `draft-${++sequence}`;

/** Drafts live in this window only. Nothing about them is stored or sent before a preview. */
export function createDefinitionDrafts() {
	const drafts = new Map<string, DefinitionDraft>();
	const listeners = new Set<(drafts: readonly DefinitionDraft[]) => void>();
	const publish = () => {
		const all = [...drafts.values()];
		for (const listener of listeners) listener(all);
	};
	return {
		subscribe(listener: (drafts: readonly DefinitionDraft[]) => void): () => void {
			listeners.add(listener);
			listener([...drafts.values()]);
			return () => void listeners.delete(listener);
		},
		/** Keeps an edited draft. One that is back at its start is forgotten. */
		keep(draft: DefinitionDraft) {
			if (isEdited(draft)) drafts.set(draft.id, draft);
			else if (!drafts.delete(draft.id)) return;
			publish();
		},
		discard(id: string) {
			if (drafts.delete(id)) publish();
		},
		clear() {
			drafts.clear();
			publish();
		},
		get: (id: string) => drafts.get(id),
		find: (scope: DefinitionScope, target: PlanSelectedObject) =>
			[...drafts.values()].find((draft) => scopeKey(draft.scope) === scopeKey(scope) && sameTarget(draft.target, target)),
	};
}

export type DefinitionDrafts = ReturnType<typeof createDefinitionDrafts>;
export const definitionDrafts = createDefinitionDrafts();
onSessionEnd(definitionDrafts.clear);
export const draftsIn = (drafts: readonly DefinitionDraft[], scope: DefinitionScope) => drafts.filter((draft) => scopeKey(draft.scope) === scopeKey(scope));
