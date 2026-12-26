import { get, writable } from "svelte/store";
import { messageFromError } from "@/lib/error-redaction";
import { reportStorageSaveError } from "@/lib/storage-save-error";
import { createTauriClient, deleteMyWorkspace, isAppError, listMyWorkspaces, saveMyWorkspace, type TauriClient } from "@/lib/tauri";
import { isRecord } from "@/lib/type-guards";
import type { MyWorkspaceUpdate } from "@/lib/my-workspace-types";
import type { JsonObject, JsonValue } from "@/lib/types";
import type { SavedWorkspace } from "@/lib/workspace-model";
import {
	browserStorage,
	readPersistedWorkspaces,
	sanitizePersistedWorkspace,
	serializePersistedWorkspaces,
	type StorageLike,
	workspaceStore,
} from "./workspaceStore";

/** Joins changes that follow each other, such as a pin and the visit it causes. */
const SAVE_DELAY_MS = 400;
const RETRY_DELAY_MS = 10_000;
const LEAVE_LIMIT_MS = 5_000;

function sameValue(left: JsonValue | undefined, right: JsonValue | undefined): boolean {
	if (Array.isArray(left) && Array.isArray(right)) {
		return left.length === right.length && left.every((item, index) => sameValue(item, right[index]));
	}
	if (isRecord(left) && isRecord(right)) {
		// Kubernetes sorts keys, so their order says nothing.
		return Object.keys({ ...left, ...right }).every((key) => sameValue(left[key], right[key]));
	}
	return left === right;
}

function asDocument(workspace: SavedWorkspace): JsonObject {
	// SAFETY: a saved workspace is JSON data, and a round trip drops the keys that are undefined.
	return JSON.parse(JSON.stringify(workspace)) as JsonObject;
}

/** What this client understands of a stored document. Null when it cannot open it. */
function readable(document: JsonObject): JsonObject | null {
	const workspace = sanitizePersistedWorkspace(document);
	return workspace && asDocument(workspace);
}

interface Kept {
	/** What the server has, as it sent it. Null while the server does not have the workspace. */
	stored: JsonObject | null;
	/** The readable form of `stored`, which this tab's changes started from. */
	base: JsonObject | null;
	/** What this tab shows. Null after a deletion that the server has not confirmed. */
	mine: JsonObject | null;
	/** A change whose answer was lost. The server may have it, so it goes again before a newer one. */
	unanswered?: Unanswered;
}

interface Unanswered {
	update: MyWorkspaceUpdate;
	mine: JsonObject;
}

/**
 * Only the fields that changed, starting from their stored values. This client reads some of them in
 * another form, which the server would take for another device's change.
 */
function changeOf(id: string, { stored, base }: Kept, mine: JsonObject): MyWorkspaceUpdate {
	if (!stored || !base) return { id, base: null, document: mine };
	const from: JsonObject = {};
	for (const key of ["id", "name", "updatedAt"]) {
		if (stored[key] !== undefined) from[key] = stored[key];
	}
	const document = { ...from };
	for (const key of Object.keys({ ...base, ...mine })) {
		if (sameValue(base[key], mine[key])) continue;
		const [was, now, shown] = [stored[key], mine[key], base[key]];
		if (was !== undefined) from[key] = was;
		if (now === undefined) delete document[key];
		else if (key === "entryPoints" && isRecord(was) && isRecord(now)) {
			// The server merges the pinned and recent items one by one.
			const changed = Object.entries(now).filter(([list, items]) => !isRecord(shown) || !sameValue(shown[list], items));
			document[key] = { ...was, ...Object.fromEntries(changed) };
		} else document[key] = now;
	}
	return { id, base: from, document };
}

/** What the server has after it saved `update`, unless other devices changed other fields. */
function afterUpdate(stored: JsonObject | null, { base, document }: MyWorkspaceUpdate): JsonObject {
	const next = { ...stored, ...document };
	for (const key of Object.keys(base ?? {})) {
		if (document[key] === undefined) delete next[key];
	}
	return next;
}

interface AccountStorageEvents {
	/** The server holds something else than this tab showed. */
	changed: () => void;
	/** Why the last save failed, or null when everything is saved. */
	unsaved: (reason: string | null) => void;
	/** A change this tab made was not kept. */
	lost: (message: string) => void;
}

/**
 * Keeps the signed-in person's workspaces on the server behind the store's synchronous storage.
 * Nothing is written to this browser, which another person may use next.
 */
export class AccountWorkspaceStorage implements StorageLike {
	#kept = new Map<string, Kept>();
	#timer: ReturnType<typeof setTimeout> | undefined;
	#work: Promise<void> = Promise.resolve();
	#closed = false;

	constructor(
		private readonly client: TauriClient,
		private readonly events: AccountStorageEvents,
		private readonly delays = { save: SAVE_DELAY_MS, retry: RETRY_DELAY_MS },
	) {}

	getItem(): string {
		return serializePersistedWorkspaces([...this.#kept.values()].flatMap(({ mine }) => {
			const workspace = mine && sanitizePersistedWorkspace(mine);
			return workspace ? [workspace] : [];
		}));
	}

	setItem(_key: string, value: string): void {
		const workspaces = readPersistedWorkspaces({ getItem: () => value, setItem: () => undefined });
		const next = new Map<string, Kept>();
		for (const workspace of workspaces) {
			const kept = this.#kept.get(workspace.id);
			next.set(workspace.id, { stored: null, base: null, ...kept, mine: asDocument(workspace) });
		}
		for (const [id, kept] of this.#kept) {
			if ((kept.base || kept.unanswered) && !next.has(id)) next.set(id, { ...kept, mine: null });
		}
		this.#kept = next;
		this.#schedule(this.delays.save);
	}

	/** Reads what other tabs and devices saved. Unsaved changes here stay. False without server storage. */
	async refresh(): Promise<boolean> {
		return this.#exclusive(async () => {
			const { available, workspaces } = await listMyWorkspaces(this.client);
			if (this.#closed || !available) return available;
			const stored = new Map(workspaces.flatMap(({ id, document }) => {
				const base = readable(document);
				return base ? [[id, { document, base }] as const] : [];
			}));
			let changed = false;
			for (const [id, { document, base }] of stored) {
				const kept = this.#kept.get(id);
				if (kept && (!this.#isSaved(kept) || sameValue(kept.stored ?? undefined, document))) continue;
				this.#kept.set(id, { stored: document, base, mine: base });
				changed = true;
			}
			for (const [id, kept] of this.#kept) {
				if (stored.has(id) || !this.#isSaved(kept)) continue;
				this.#kept.delete(id);
				changed = true;
			}
			if (changed) this.events.changed();
			return true;
		});
	}

	/** Saves now instead of after the delay. */
	async flush(): Promise<void> {
		clearTimeout(this.#timer);
		this.#timer = undefined;
		await this.#exclusive(() => this.#save());
	}

	/** Ends all work. A closed storage neither saves nor reports anything. */
	close(): void {
		this.#closed = true;
		clearTimeout(this.#timer);
	}

	#isSaved({ base, mine, unanswered }: Kept): boolean {
		return !unanswered && base !== null && mine !== null && sameValue(base, mine);
	}

	#schedule(delay: number): void {
		if (this.#closed) return;
		clearTimeout(this.#timer);
		this.#timer = setTimeout(() => void this.flush(), delay);
	}

	/** One request at a time, so an older answer never replaces a newer one. */
	#exclusive<Result>(work: () => Promise<Result>): Promise<Result> {
		const result = this.#work.then(work);
		this.#work = result.then(() => undefined, () => undefined);
		return result;
	}

	async #save(): Promise<void> {
		let changed = false;
		let failure: string | null = null;
		for (const id of [...this.#kept.keys()]) {
			if (this.#closed) return;
			// A previous request may have given the user time to undo a change or deletion.
			const kept = this.#kept.get(id);
			if (!kept || this.#isSaved(kept)) continue;
			try {
				changed = await this.#saveOne(id, kept) || changed;
			} catch (error) {
				failure = messageFromError(error);
			}
		}
		if (this.#closed) return;
		if (changed) this.events.changed();
		this.events.unsaved(failure);
		if (failure !== null) this.#schedule(this.delays.retry);
	}

	/** True when this tab must show something else than before. */
	async #saveOne(id: string, kept: Kept): Promise<boolean> {
		if (!kept.mine) {
			await deleteMyWorkspace(this.client, id);
			// The person may have imported the workspace again meanwhile.
			const now = this.#kept.get(id);
			if (now?.mine) this.#kept.set(id, { stored: null, base: null, mine: now.mine });
			else this.#kept.delete(id);
			return false;
		}
		const sent = kept.unanswered ?? { update: changeOf(id, kept, kept.mine), mine: kept.mine };
		const { update, mine } = sent;
		const result = await saveMyWorkspace(this.client, update).catch((error) => {
			const now = this.#kept.get(id) ?? { ...kept, mine: null };
			// A refused change was not saved. Any other failure may hide that it was.
			if (isAppError(error) && error.kind === "validation") delete now.unanswered;
			else this.#kept.set(id, { ...now, unanswered: sent });
			throw error;
		});
		if (this.#closed) return false;
		const now = this.#kept.get(id);
		if (result.outcome === "deleted") {
			this.#kept.delete(id);
			return true;
		}
		const stored = readable(result.document);
		if (!sameValue(now?.mine ?? null, mine)) {
			// A newer change or a deletion waits. After a save it starts from `mine`. After a conflict it
			// still starts where it did, so the server answers it too.
			const newer = now?.mine ?? null;
			if (result.outcome === "saved") this.#kept.set(id, { stored: afterUpdate(kept.stored, update), base: mine, mine: newer });
			else if (newer) this.#kept.set(id, { stored: kept.stored, base: kept.base, mine: newer });
			// A deletion needs to know only that the server has the workspace.
			else this.#kept.set(id, { stored: result.document, base: result.document, mine: null });
			this.#schedule(this.delays.save);
			return false;
		}
		if (stored) this.#kept.set(id, { stored: result.document, base: stored, mine: stored });
		else this.#kept.delete(id);
		if (result.outcome === "conflict") {
			this.events.lost(`Your last change to ${String(mine.name)} was not saved, because the same part was changed in another tab or on another device. This is the version from there.`);
		}
		return !sameValue(stored ?? undefined, mine);
	}
}

export interface AccountWorkspacesState {
	/** `browser` keeps workspaces in this browser, `account` on the server. */
	place: "browser" | "account";
	/** Why the server's workspaces could not be read. This browser's own are shown instead. */
	loadError: string | null;
	/** Why changes are not on the server yet. They are saved again later. */
	unsaved: string | null;
}

const IN_BROWSER: AccountWorkspacesState = { place: "browser", loadError: null, unsaved: null };
export const accountWorkspaces = writable<AccountWorkspacesState>(IN_BROWSER);
let active: AccountWorkspaceStorage | null = null;
let starts = 0;

/** Uses the signed-in person's workspaces if the server keeps them. Never rejects. */
export async function startAccountWorkspaces(client: TauriClient = createTauriClient()): Promise<void> {
	stopAccountWorkspaces();
	const start = starts;
	const storage = new AccountWorkspaceStorage(client, {
		changed: () => {
			if (active === storage) workspaceStore.refreshFromStorage();
		},
		unsaved: (unsaved) => {
			if (unsaved !== null && get(accountWorkspaces).unsaved === null) {
				reportStorageSaveError("Workspace changes are not saved to your account yet. KubeCove keeps trying.");
			}
			accountWorkspaces.update((state) => ({ ...state, unsaved }));
		},
		lost: reportStorageSaveError,
	});
	try {
		const available = await storage.refresh();
		if (start !== starts || !available) return;
		active = storage;
		workspaceStore.useStorage(storage);
		accountWorkspaces.set({ ...IN_BROWSER, place: "account" });
	} catch (error) {
		if (start === starts) accountWorkspaces.set({ ...IN_BROWSER, loadError: messageFromError(error) });
	}
}

/** Forgets the person's workspaces. This browser's own workspaces return. */
export function stopAccountWorkspaces(): void {
	starts += 1;
	accountWorkspaces.set(IN_BROWSER);
	if (!active) return;
	active.close();
	active = null;
	workspaceStore.useStorage(browserStorage());
}

/** Reads what other devices saved. A failure keeps what is shown. */
export function refreshAccountWorkspaces(): void {
	active?.refresh().catch(() => undefined);
}

export async function saveAccountWorkspacesNow(): Promise<void> {
	await active?.flush();
}

/** Saves what is still waiting before the session ends. A server that does not answer holds nobody back. */
export async function saveAccountWorkspacesBeforeLeaving(): Promise<void> {
	let timer: ReturnType<typeof setTimeout> | undefined;
	const limit = new Promise<void>((resolve) => { timer = setTimeout(resolve, LEAVE_LIMIT_MS); });
	// A second round sends what was changed after a save that had no answer yet.
	await Promise.race([saveAccountWorkspacesNow().then(saveAccountWorkspacesNow), limit]);
	clearTimeout(timer);
}

/** Workspaces that only this browser has. */
export function browserOnlyWorkspaces(account: SavedWorkspace[]): SavedWorkspace[] {
	return readPersistedWorkspaces().filter(({ id }) => !account.some((workspace) => workspace.id === id));
}

/** Copies this browser's workspaces to the account. The browser keeps its own copies. */
export function copyBrowserWorkspacesToAccount(): void {
	if (!active) return;
	const workspaces = get(workspaceStore.workspaces);
	active.setItem("", serializePersistedWorkspaces([...workspaces, ...browserOnlyWorkspaces(workspaces)]));
	workspaceStore.refreshFromStorage();
}

globalThis.document?.addEventListener?.("visibilitychange", () => {
	if (globalThis.document.visibilityState === "visible") refreshAccountWorkspaces();
	else void saveAccountWorkspacesNow();
});
