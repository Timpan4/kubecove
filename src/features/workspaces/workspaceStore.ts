import { derived, get, type Readable, writable } from "svelte/store";
import { diagnosticLog } from "@/lib/diagnostics";
import { kindKey } from "@/lib/kind-identity";
import { reportStorageSaveError } from "@/lib/storage-save-error";
import { isRecord, isString } from "@/lib/type-guards";
import type { JsonValue, ResourceSummary } from "@/lib/types";
import {
	entryPointFromApplication,
	entryPointFromNamespace,
	entryPointFromResource,
	type normalizeEntryPoints,
	type ResourceEntryPointCoverage,
	reconcileEntryPoints,
	recordRecentEntry,
	togglePinnedEntry,
	updateWorkspaceEntryPointsInCollection,
} from "@/lib/workspace-entry-points";
import {
	type CreateWorkspaceInput,
	createSavedPortForward,
	createWorkspaceRecord,
	normalizeSavedPortForwardInput,
	reconcileSavedPortForwardsForScope,
	type SavedPortForwardUpdates,
	type SavedWorkspace,
	type SavePortForwardInput,
	updateWorkspaceRecord,
	type WorkspaceRbacReview,
	type WorkspaceScope,
	workspaceScopeContexts,
} from "@/lib/workspace-model";
import {
	applyWorkspaceImport,
	type WorkspaceImportDecisions,
	type WorkspaceImportPreview,
	type WorkspaceImportResult,
	} from "./workspace-sharing";

const WORKSPACE_STORAGE_KEY = "kubecove-workspaces";

export interface StorageLike {
	getItem: (key: string) => string | null;
	setItem: (key: string, value: string) => void;
}

interface WorkspaceState {
	workspaces: SavedWorkspace[];
	/** Outlives its entry in `workspaces` when another tab deletes the workspace that is open here. */
	selectedWorkspace: SavedWorkspace | null;
}

export interface WorkspaceStore {
	subscribe: Readable<WorkspaceState>["subscribe"];
	workspaces: Readable<SavedWorkspace[]>;
	selectedWorkspaceId: Readable<string | null>;
	selectedWorkspace: Readable<SavedWorkspace | null>;
	/** What another tab did to the open workspace that this tab does not follow. */
	selectedWorkspaceNotice: Readable<string | null>;
	/** Reads what another tab saved. The open workspace stays open, in the scope it was opened with. */
	refreshFromStorage: () => void;
	/** Reads and saves somewhere else from now on, and closes the open workspace. */
	useStorage: (next: StorageLike | null) => void;
	createWorkspace: (input: CreateWorkspaceInput) => SavedWorkspace;
	updateWorkspace: (id: string, input: CreateWorkspaceInput) => void;
	/** Throws, and changes nothing, if the stored workspace cannot hold the forward. */
	saveSavedPortForward: (
		workspaceId: string,
		input: SavePortForwardInput,
	) => void;
	/** Changes nothing if another tab deleted the workspace or the forward, or removed the forward's context. */
	updateSavedPortForward: (
		workspaceId: string,
		portForwardId: string,
		updates: SavedPortForwardUpdates,
	) => void;
	deleteSavedPortForward: (workspaceId: string, portForwardId: string) => void;
	/** Throws, and changes nothing, if the workspace is no longer stored. */
	updateRbacReviews: (
		workspaceId: string,
		change: (stored: WorkspaceRbacReview[]) => WorkspaceRbacReview[],
	) => void;
	togglePinnedResource: (workspaceId: string, resource: ResourceSummary) => void;
	/** Changes a workspace's stored named views. Throws, and changes nothing, if they cannot be saved. */
	updateNamedViews: (workspaceId: string, change: (stored: JsonValue[]) => JsonValue[]) => void;
	recordRecentNamespace: (workspaceId: string, clusterContext: string, namespace: string) => void;
	recordRecentApplication: (
		workspaceId: string,
		clusterContext: string,
		name: string,
		namespace?: string | null,
	) => void;
	recordRecentResource: (workspaceId: string, resource: ResourceSummary) => void;
	reconcileEntryPoints: (
		workspaceId: string,
		resources: ResourceSummary[],
		coverage: ResourceEntryPointCoverage[],
	) => void;
	importWorkspaces: (
		preview: WorkspaceImportPreview,
		decisions: WorkspaceImportDecisions,
	) => WorkspaceImportResult;
	deleteWorkspace: (id: string) => void;
	openWorkspace: (id: string) => void;
	clearSelectedWorkspace: () => void;
}

export function browserStorage(): StorageLike | null {
	try {
		return globalThis.localStorage ?? null;
	} catch {
		// The browser blocks storage for this site. Workspaces then last as long as the page.
		return null;
	}
}

export function readPersistedWorkspaces(
	storage: StorageLike | null = browserStorage(),
): SavedWorkspace[] {
	return parsePersistedWorkspaces(storage) ?? [];
}

/** Null when storage cannot be read or holds something else than a workspace list. */
function parsePersistedWorkspaces(storage: StorageLike | null): SavedWorkspace[] | null {
	if (!storage) return null;
	try {
		const raw = storage.getItem(WORKSPACE_STORAGE_KEY);
		if (!raw) return [];
		const parsed: JsonValue = JSON.parse(raw);
		const state = isRecord(parsed) && isRecord(parsed.state) ? parsed.state : null;
		return Array.isArray(state?.workspaces)
			? state.workspaces.flatMap((workspace) => {
					const sanitized = sanitizePersistedWorkspace(workspace);
					return sanitized ? [sanitized] : [];
				})
			: null;
	} catch {
		return null;
	}
}

/// localStorage content is untrusted input: drop entries whose required shape
/// does not match instead of casting them into the store.
export function sanitizePersistedWorkspace(value: JsonValue): SavedWorkspace | null {
	if (!isRecord(value)) {
		return null;
	}
	const record = value;
	const scope = record.scope;
	if (
		!isString(record.id) ||
		record.id.length === 0 ||
		!isString(record.name) ||
		!isString(record.createdAt) ||
		!isString(record.updatedAt) ||
		!isRecord(scope)
	) {
		return null;
	}
	const scopeRecord = scope;
	if (
		!isString(scopeRecord.clusterContext) ||
		!isStringArray(scopeRecord.namespaces) ||
		!isValidKindSelections(scopeRecord.kinds) ||
		!isString(scopeRecord.argoAppFilter) ||
		(scopeRecord.layout !== "overview" && scopeRecord.layout !== "resources") ||
		!isRecordArray(record.shortcuts) ||
		!isRecordArray(record.portForwards)
	) {
		return null;
	}
	// SAFETY: required workspace, scope, shortcut, and port-forward containers are validated above.
	// @ts-expect-error: validated JsonObject does not structurally expose the persisted workspace fields.
	const persistedWorkspace = record as SavedWorkspace;
	return {
		...persistedWorkspace,
		rbacReviews: sanitizeRbacReviews(record.rbacReviews),
	};
}

function sanitizeRbacReviews(value: JsonValue | undefined): WorkspaceRbacReview[] {
	if (!Array.isArray(value)) return [];
	return value.flatMap((item) => {
		if (!isRecord(item)) return [];
		const review = item;
		if (
			!isString(review.clusterContext) || !review.clusterContext ||
			!isString(review.objectKey) || !review.objectKey ||
			!isString(review.evidenceFingerprint) ||
			!/^rbac-v1-[a-z0-9]+$/.test(review.evidenceFingerprint) ||
			(review.disposition !== "expected" && review.disposition !== "anomalous") ||
			!isString(review.note) || !review.note.trim() ||
			!isString(review.reviewedAt) || Number.isNaN(Date.parse(review.reviewedAt))
		) return [];
		return [{
			clusterContext: review.clusterContext,
			objectKey: review.objectKey,
			evidenceFingerprint: review.evidenceFingerprint,
			disposition: review.disposition,
			note: review.note.trim(),
			reviewedAt: review.reviewedAt,
		}];
	});
}

function isStringArray(value: JsonValue | undefined): boolean {
	return Array.isArray(value) && value.every(isString);
}

function isRecordArray(value: JsonValue | undefined): boolean {
	return Array.isArray(value) && value.every(isRecord);
}

function isValidKindSelections(value: JsonValue | undefined): boolean {
	return (
		Array.isArray(value) &&
		value.every(
			(item) =>
				isString(item) || isRecord(item),
		)
	);
}

export function writePersistedWorkspaces(
	workspaces: SavedWorkspace[],
	storage: StorageLike | null = browserStorage(),
): void {
	if (!storage) return;
	storage.setItem(WORKSPACE_STORAGE_KEY, serializePersistedWorkspaces(workspaces));
}

export function serializePersistedWorkspaces(workspaces: SavedWorkspace[]): string {
	return JSON.stringify({ state: { workspaces }, version: 0 });
}

function saveWorkspaces(workspaces: SavedWorkspace[], storage?: StorageLike | null): void {
	try {
		writePersistedWorkspaces(workspaces, storage);
	} catch (error) {
		reportStorageSaveError("The workspace change was not saved. Browser storage is full or unavailable.");
		throw error;
	}
}

function sameJson<Value>(left: Value, right: Value): boolean {
	return JSON.stringify(left) === JSON.stringify(right);
}

/**
 * Compares what the scope selects, field by field: a stored scope lacks the keys that are undefined here.
 * The cluster group name and the shortcut preferences select nothing.
 */
function sameScope(left: WorkspaceScope, right: WorkspaceScope): boolean {
	const selection = (scope: WorkspaceScope) => [
		workspaceScopeContexts(scope),
		scope.namespaces,
		scope.kinds.map(kindKey),
		scope.gitOpsFilter ?? "",
		scope.argoAppFilter,
		scope.layout,
	];
	return sameJson(selection(left), selection(right));
}

/** Another tab changed the workspace so that it cannot hold a change. The message is written for the user. */
export class WorkspaceChangedError extends Error {}

function requireSavedWorkspace(workspaces: SavedWorkspace[], id: string): SavedWorkspace {
	const workspace = workspaces.find((item) => item.id === id);
	if (!workspace) {
		throw new WorkspaceChangedError("Not saved. Another tab or device deleted this workspace. Open or create another workspace to save it.");
	}
	return workspace;
}

/** Throws unless the workspace is stored and its scope has the context. */
export function requireSavedWorkspaceContext(workspaces: SavedWorkspace[], id: string, clusterContext: string): SavedWorkspace {
	const workspace = requireSavedWorkspace(workspaces, id);
	if (!workspaceScopeContexts(workspace.scope).includes(clusterContext)) {
		throw new WorkspaceChangedError(`Not saved. Another tab or device removed the context ${clusterContext} from this workspace. Add the context back, or save it in another workspace.`);
	}
	return workspace;
}

/**
 * The open workspace follows what other tabs save, except for its scope: the
 * page must not move to another cluster or namespace while someone works in it.
 */
function withStoredSelection(state: WorkspaceState): WorkspaceState {
	const open = state.selectedWorkspace;
	const stored = state.workspaces.find((workspace) => workspace.id === open?.id);
	if (!open || !stored) return state;
	if (sameScope(stored.scope, open.scope)) return { ...state, selectedWorkspace: stored };
	return {
		...state,
		selectedWorkspace: {
			...stored,
			scope: open.scope,
			shortcuts: open.shortcuts,
			portForwards: reconcileSavedPortForwardsForScope(stored.portForwards ?? [], open.scope),
		},
	};
}

function selectedWorkspaceNotice({ workspaces, selectedWorkspace: open }: WorkspaceState): string | null {
	if (!open) return null;
	const stored = workspaces.find((workspace) => workspace.id === open.id);
	if (!stored) return "This workspace was deleted in another tab or on another device. You can finish here, but changes to the workspace are no longer saved.";
	if (sameScope(stored.scope, open.scope)) return null;
	return "The scope of this workspace was changed in another tab or on another device. This tab keeps the scope it opened with until you reload the page.";
}

export function createWorkspaceStore(
	initialStorage: StorageLike | null = browserStorage(),
): WorkspaceStore {
	let storage = initialStorage;
	const state = writable<WorkspaceState>({
		workspaces: readPersistedWorkspaces(storage),
		selectedWorkspace: null,
	});

	/**
	 * The state with the stored list, which another tab may have changed. An
	 * unreadable list leaves this tab's own, so the next change repairs it.
	 * Unchanged workspaces keep their identity.
	 */
	function readState(): WorkspaceState {
		const current = get(state);
		const stored = parsePersistedWorkspaces(storage);
		if (!stored) return current;
		return {
			...current,
			workspaces: stored.map((workspace) => {
				const known = current.workspaces.find((item) => item.id === workspace.id);
				return known && sameJson(known, workspace) ? known : workspace;
			}),
		};
	}

	function updateAndPersist(
		recipe: (current: WorkspaceState) => WorkspaceState,
	) {
		const next = recipe(readState());
		saveWorkspaces(next.workspaces, storage);
		state.set(withStoredSelection(next));
	}

	function updateWorkspaceEntryPoints(
		workspaceId: string,
		recipe: (
			entryPoints: ReturnType<typeof normalizeEntryPoints>,
			now: string,
		) => ReturnType<typeof normalizeEntryPoints>,
		save = writePersistedWorkspaces,
	) {
		const current = readState();
		const now = new Date().toISOString();
		const workspaces = updateWorkspaceEntryPointsInCollection(
			current.workspaces,
			workspaceId,
			recipe,
			now,
		);
		if (!workspaces) return;
		save(workspaces, storage);
		state.set(withStoredSelection({ ...current, workspaces }));
	}

	/** For entries the app keeps by itself: full storage must not stop the navigation that caused them. */
	function updateEntryPointsIfPossible(...change: Parameters<typeof updateWorkspaceEntryPoints>) {
		try {
			updateWorkspaceEntryPoints(...change);
		} catch (error) {
			diagnosticLog("workspace.entry-points.save.error", {
				error: error instanceof Error ? error.message : String(error),
			});
		}
	}

	function updateNamedViews(workspaceId: string, change: (stored: JsonValue[]) => JsonValue[]) {
		const current = readState();
		requireSavedWorkspace(current.workspaces, workspaceId);
		const workspaces = current.workspaces.map((workspace) => workspace.id === workspaceId
			? { ...workspace, namedViews: change(Array.isArray(workspace.namedViews) ? workspace.namedViews : []) }
			: workspace);
		writePersistedWorkspaces(workspaces, storage);
		state.set(withStoredSelection({ ...current, workspaces }));
	}

	return {
		subscribe: state.subscribe,
		updateNamedViews,
		workspaces: derived(state, ($state) => $state.workspaces),
		selectedWorkspaceId: derived(state, ($state) => $state.selectedWorkspace?.id ?? null),
		selectedWorkspace: derived(state, ($state) => $state.selectedWorkspace),
		selectedWorkspaceNotice: derived(state, selectedWorkspaceNotice),
		refreshFromStorage: () => state.set(withStoredSelection(readState())),
		useStorage: (next) => {
			storage = next;
			state.set({ workspaces: readPersistedWorkspaces(next), selectedWorkspace: null });
		},
		createWorkspace: (input) => {
			const workspace = createWorkspaceRecord(input);
			updateAndPersist((current) => ({
				workspaces: [workspace, ...current.workspaces],
				selectedWorkspace: workspace,
			}));
			return workspace;
		},
		updateWorkspace: (id, input) => {
			updateAndPersist((current) => ({
				...current,
				workspaces: current.workspaces.map((workspace) =>
					workspace.id === id ? updateWorkspaceRecord(workspace, input) : workspace,
				),
			}));
		},
		saveSavedPortForward: (workspaceId, input) => {
			const savedPortForward = createSavedPortForward(input);
			updateAndPersist((current) => {
				requireSavedWorkspaceContext(current.workspaces, workspaceId, savedPortForward.clusterContext);
				return {
					...current,
					workspaces: current.workspaces.map((workspace) => {
						if (workspace.id !== workspaceId) return workspace;
						return {
							...workspace,
							portForwards: reconcileSavedPortForwardsForScope(
								[savedPortForward, ...(workspace.portForwards ?? [])],
								workspace.scope,
							),
							updatedAt: savedPortForward.updatedAt,
						};
					}),
				};
			});
		},
		updateSavedPortForward: (workspaceId, portForwardId, updates) => {
			updateAndPersist((current) => {
				const now = new Date().toISOString();
				return {
					...current,
					workspaces: current.workspaces.map((workspace) =>
						workspace.id === workspaceId
							? {
									...workspace,
									portForwards: reconcileSavedPortForwardsForScope(
										(workspace.portForwards ?? []).map((portForward) => {
											if (portForward.id !== portForwardId) return portForward;
											const next = { ...portForward, ...updates };
											if (!workspaceScopeContexts(workspace.scope).includes(next.clusterContext.trim())) return portForward;
											return {
												...next,
												...normalizeSavedPortForwardInput(next),
												updatedAt: now,
											};
										}),
										workspace.scope,
									),
									updatedAt: now,
								}
							: workspace,
					),
				};
			});
		},
		deleteSavedPortForward: (workspaceId, portForwardId) => {
			updateAndPersist((current) => {
				const now = new Date().toISOString();
				return {
					...current,
					workspaces: current.workspaces.map((workspace) =>
						workspace.id === workspaceId
							? {
									...workspace,
									portForwards: (workspace.portForwards ?? []).filter(
										(portForward) => portForward.id !== portForwardId,
									),
									updatedAt: now,
								}
							: workspace,
					),
				};
			});
		},
		updateRbacReviews: (workspaceId, change) => {
			updateAndPersist((current) => {
				requireSavedWorkspace(current.workspaces, workspaceId);
				const now = new Date().toISOString();
				return {
					...current,
					workspaces: current.workspaces.map((workspace) =>
						workspace.id === workspaceId
							? { ...workspace, rbacReviews: change(workspace.rbacReviews ?? []), updatedAt: now }
							: workspace,
					),
				};
			});
		},
		togglePinnedResource: (workspaceId, resource) => {
			updateWorkspaceEntryPoints(workspaceId, (entryPoints, now) =>
				togglePinnedEntry(entryPoints, entryPointFromResource(resource, now)),
				saveWorkspaces,
			);
		},
		recordRecentNamespace: (workspaceId, clusterContext, namespace) => {
			updateEntryPointsIfPossible(workspaceId, (entryPoints, now) =>
				recordRecentEntry(
					entryPoints,
					entryPointFromNamespace(clusterContext, namespace, now),
				),
			);
		},
		recordRecentApplication: (workspaceId, clusterContext, name, namespace) => {
			updateEntryPointsIfPossible(workspaceId, (entryPoints, now) =>
				recordRecentEntry(
					entryPoints,
					entryPointFromApplication(clusterContext, name, namespace, now),
				),
			);
		},
		recordRecentResource: (workspaceId, resource) => {
			updateEntryPointsIfPossible(workspaceId, (entryPoints, now) =>
				recordRecentEntry(entryPoints, entryPointFromResource(resource, now)),
			);
		},
		reconcileEntryPoints: (workspaceId, resources, coverage) => {
			updateEntryPointsIfPossible(workspaceId, (entryPoints) =>
				reconcileEntryPoints(entryPoints, resources, coverage),
			);
		},
		importWorkspaces: (preview, decisions) => {
			let result: WorkspaceImportResult = {
				workspaces: [],
				added: 0,
				replaced: 0,
				skipped: 0,
			};
			updateAndPersist((current) => {
				result = applyWorkspaceImport(current.workspaces, preview, decisions);
				return {
					workspaces: result.workspaces,
					selectedWorkspace: current.selectedWorkspace,
				};
			});
			return result;
		},
		deleteWorkspace: (id) => {
			updateAndPersist((current) => ({
				workspaces: current.workspaces.filter((workspace) => workspace.id !== id),
				selectedWorkspace:
					current.selectedWorkspace?.id === id
						? null
						: current.selectedWorkspace,
			}));
		},
		openWorkspace: (id) => {
			state.update((current) => ({
				...current,
				selectedWorkspace:
					current.workspaces.find((workspace) => workspace.id === id) ?? null,
			}));
		},
		clearSelectedWorkspace: () => {
			state.update((current) => ({ ...current, selectedWorkspace: null }));
		},
	};
}

export const workspaceStore = createWorkspaceStore();

// The browser reports only what other tabs wrote. A null key means they cleared everything.
globalThis.window?.addEventListener?.("storage", ({ key }) => {
	if (key === WORKSPACE_STORAGE_KEY || key === null) workspaceStore.refreshFromStorage();
});
