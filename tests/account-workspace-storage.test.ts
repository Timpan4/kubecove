import { describe, expect, test } from "bun:test";
import { AccountWorkspaceStorage } from "../src/features/workspaces/accountWorkspaces";
import { readPersistedWorkspaces, serializePersistedWorkspaces } from "../src/features/workspaces/workspaceStore";
import type { MyWorkspace, MyWorkspaceSaved, MyWorkspaceUpdate } from "../src/lib/my-workspace-types";
import type { TauriClient } from "../src/lib/tauri";
import { entryPointFromNamespace } from "../src/lib/workspace-entry-points";
import type { JsonObject } from "../src/lib/types";
import { createWorkspaceRecord, type SavedWorkspace, type WorkspaceRbacReview } from "../src/lib/workspace-model";

function record(name: string): SavedWorkspace {
	return createWorkspaceRecord({ name, clusterContext: "kind-dev", namespaces: ["default"] }, "2026-06-16T12:00:00.000Z");
}

function json(workspace: SavedWorkspace): JsonObject {
	const document: JsonObject = JSON.parse(JSON.stringify(workspace));
	return document;
}

interface Answers {
	answer: ((update: MyWorkspaceUpdate) => Promise<MyWorkspaceSaved>) | null;
	onDelete: (() => Promise<void>) | null;
}

interface Seen {
	changed: number;
	unsaved: (string | null)[];
	lost: string[];
}

/** A server that saves what it is given unless a test answers itself. */
function server(...workspaces: SavedWorkspace[]) {
	const stored = new Map<string, JsonObject>(workspaces.map((workspace) => [workspace.id, json(workspace)]));
	const calls: string[] = [];
	const updates: MyWorkspaceUpdate[] = [];
	const state: Answers = { answer: null, onDelete: null };
	async function respond(command: string, args: { update?: MyWorkspaceUpdate; id?: string }) {
		calls.push(command);
		if (command === "list_my_workspaces") {
			return { available: true, workspaces: [...stored].map(([id, document]): MyWorkspace => ({ id, document })) };
		}
		if (args.id) {
			await state.onDelete?.();
			stored.delete(args.id);
			return null;
		}
		if (!args.update) throw new Error(`unexpected ${command}`);
		updates.push(args.update);
		if (state.answer) return state.answer(args.update);
		const document = { ...stored.get(args.update.id), ...args.update.document };
		stored.set(args.update.id, document);
		return { outcome: "saved", document };
	}
	const client: TauriClient = {
		// SAFETY: only the three workspace wrappers call this client, and `respond` answers with their types.
		invoke: async <T, Args extends object = object>(command: string, args?: Args) => (await respond(command, args ?? {})) as T,
	};
	return { state, client, stored, calls, updates };
}

function open(client: TauriClient) {
	const seen: Seen = { changed: 0, unsaved: [], lost: [] };
	const storage = new AccountWorkspaceStorage(client, {
		changed: () => { seen.changed += 1; },
		unsaved: (reason) => seen.unsaved.push(reason),
		lost: (message) => seen.lost.push(message),
	}, { save: 60_000, retry: 60_000 });
	return {
		seen,
		storage,
		shown: () => readPersistedWorkspaces(storage),
		set: (...workspaces: SavedWorkspace[]) => storage.setItem("", serializePersistedWorkspaces(workspaces)),
	};
}

describe("workspaces kept on the server", () => {
	test("saves only what changed, starting from what the server had", async () => {
		const [first, second] = [record("First"), record("Second")];
		const { client, updates } = server(first, second);
		const tab = open(client);
		await tab.storage.refresh();
		tab.set({ ...first, name: "Renamed" }, second);
		await tab.storage.flush();
		expect(updates).toHaveLength(1);
		expect(Object.keys(updates[0]?.base ?? {}).sort()).toEqual(["id", "name", "updatedAt"]);
		expect(updates[0]?.base?.name).toBe("First");
		expect(updates[0]?.document.name).toBe("Renamed");
		await tab.storage.flush();
		expect(updates).toHaveLength(1);
		tab.storage.close();
	});

	test("shows what the server merged from another device", async () => {
		const workspace = record("First");
		const { client, state } = server(workspace);
		const tab = open(client);
		await tab.storage.refresh();
		state.answer = async ({ document }) => ({ outcome: "saved", document: { ...json(workspace), ...document, scope: json({ ...workspace, scope: { ...workspace.scope, namespaces: ["other"] } }).scope } });
		tab.set({ ...workspace, name: "Renamed" });
		const before = tab.seen.changed;
		await tab.storage.flush();
		expect(tab.seen.changed).toBe(before + 1);
		expect(tab.shown()[0]).toMatchObject({ name: "Renamed", scope: { namespaces: ["other"] } });
		tab.storage.close();
	});

	test("a change made while another is being saved is kept and saved from there", async () => {
		const workspace = record("First");
		const { client, state, updates } = server(workspace);
		const tab = open(client);
		await tab.storage.refresh();
		state.answer = async ({ document }) => {
			state.answer = null;
			tab.set({ ...workspace, name: "Third" });
			return { outcome: "saved", document: { ...json(workspace), ...document } };
		};
		tab.set({ ...workspace, name: "Second" });
		await tab.storage.flush();
		expect(tab.shown()[0]?.name).toBe("Third");
		await tab.storage.flush();
		expect(updates.map(({ base, document }) => [base?.name, document.name])).toEqual([["First", "Second"], ["Second", "Third"]]);
		tab.storage.close();
	});

	test("a workspace deleted while it is being created is also deleted on the server", async () => {
		const workspace = record("First");
		const { client, state, stored } = server();
		const tab = open(client);
		await tab.storage.refresh();
		state.answer = async ({ id, document }) => {
			stored.set(id, document);
			tab.set();
			return { outcome: "saved", document };
		};
		tab.set(workspace);
		await tab.storage.flush();
		await tab.storage.flush();
		expect(stored.size).toBe(0);
		expect(tab.shown()).toEqual([]);
		tab.storage.close();
	});

	test("an undone deletion waiting behind another save never reaches the server", async () => {
		const [first, second] = [record("First"), record("Second")];
		const { client, calls, state, stored } = server(first, second);
		const tab = open(client);
		await tab.storage.refresh();
		const renamed = { ...first, name: "Renamed" };
		tab.set(renamed);
		state.answer = async () => {
			stored.set(second.id, { ...json(second), name: "Other device" });
			tab.set(renamed, second);
			return { outcome: "saved", document: json(renamed) };
		};
		await tab.storage.flush();
		tab.storage.close();
		expect(calls).not.toContain("delete_my_workspace");
		expect(stored.get(second.id)?.name).toBe("Other device");
	});

	test("a workspace imported again while it is being deleted is created again", async () => {
		const workspace = record("First");
		const { client, state, stored } = server(workspace);
		const tab = open(client);
		await tab.storage.refresh();
		tab.set();
		state.onDelete = async () => tab.set(workspace);
		await tab.storage.flush();
		await tab.storage.flush();
		expect([...stored.keys()]).toEqual([workspace.id]);
		tab.storage.close();
	});

	test("a conflict shows the other device's version and says so", async () => {
		const workspace = record("First");
		const { client, state } = server(workspace);
		const tab = open(client);
		await tab.storage.refresh();
		state.answer = async () => ({ outcome: "conflict", document: { ...json(workspace), name: "Theirs" } });
		tab.set({ ...workspace, name: "Mine" });
		await tab.storage.flush();
		expect(tab.shown()[0]?.name).toBe("Theirs");
		expect(tab.seen.lost).toHaveLength(1);
		tab.storage.close();
	});

	test("a workspace deleted during a conflicting save stays deleted", async () => {
		const workspace = record("First");
		const { client, state, stored } = server(workspace);
		const tab = open(client);
		await tab.storage.refresh();
		state.answer = async () => {
			tab.set();
			return { outcome: "conflict", document: { ...json(workspace), name: "Theirs" } };
		};
		tab.set({ ...workspace, name: "Mine" });
		await tab.storage.flush();
		expect(tab.shown()).toEqual([]);
		await tab.storage.flush();
		expect(stored.size).toBe(0);
		tab.storage.close();
	});

	test("a change starts from the stored value where this version reads it in another form", async () => {
		const workspace = record("First");
		const { client, stored, updates } = server(workspace);
		// An older client saved no reviews, and a newer one added a list of entry points.
		const document: JsonObject = { ...json(workspace), entryPoints: { pinned: [], recent: [], later: [1] }, extra: true };
		delete document.rbacReviews;
		stored.set(workspace.id, document);
		const tab = open(client);
		await tab.storage.refresh();
		const [shown] = tab.shown();
		if (!shown) throw new Error("the workspace is readable");
		const review: WorkspaceRbacReview = { clusterContext: "kind-dev", objectKey: "role", evidenceFingerprint: "rbac-v1-a", disposition: "expected", note: "Known", reviewedAt: "2026-06-16T12:00:00.000Z" };
		tab.set({ ...shown, rbacReviews: [review], entryPoints: { pinned: [], recent: [entryPointFromNamespace("kind-dev", "default")] } });
		await tab.storage.flush();
		const update = updates[0];
		expect(update?.document.rbacReviews).toHaveLength(1);
		expect(update?.base).not.toHaveProperty("rbacReviews");
		expect(update?.document).not.toHaveProperty("extra");
		expect(update?.base?.entryPoints).toEqual({ pinned: [], recent: [], later: [1] });
		expect(update?.document.entryPoints).toMatchObject({ later: [1] });
		tab.storage.close();
	});

	test("a workspace deleted on another device goes away", async () => {
		const [first, second] = [record("First"), record("Second")];
		const { client, state, stored } = server(first, second);
		const tab = open(client);
		await tab.storage.refresh();
		state.answer = async () => ({ outcome: "deleted" });
		tab.set({ ...first, name: "Mine" }, second);
		await tab.storage.flush();
		expect(tab.shown().map(({ name }) => name)).toEqual(["Second"]);
		stored.delete(first.id);
		stored.delete(second.id);
		await tab.storage.refresh();
		expect(tab.shown()).toEqual([]);
		tab.storage.close();
	});

	test("a failed save is reported, keeps the change through a refresh and is tried again", async () => {
		const workspace = record("First");
		const { client, state, stored } = server(workspace);
		const tab = open(client);
		await tab.storage.refresh();
		state.answer = async () => { throw new Error("offline"); };
		tab.set({ ...workspace, name: "Mine" });
		await tab.storage.flush();
		expect(tab.seen.unsaved.at(-1)).toBe("offline");
		await tab.storage.refresh();
		expect(tab.shown()[0]?.name).toBe("Mine");
		state.answer = null;
		await tab.storage.flush();
		expect(tab.seen.unsaved.at(-1)).toBeNull();
		expect(stored.get(workspace.id)?.name).toBe("Mine");
		tab.storage.close();
	});

	test("a change saved without an answer is not mistaken for another device's", async () => {
		const workspace = record("First");
		const { client, state, updates } = server(workspace);
		const tab = open(client);
		await tab.storage.refresh();
		for (const kept of [workspace, record("New")]) {
			updates.length = 0;
			state.answer = async () => { throw { kind: "network", message: "the answer was lost" }; };
			tab.set({ ...kept, name: "Second" });
			await tab.storage.flush();
			state.answer = null;
			tab.set({ ...kept, name: "Third" });
			await tab.storage.flush();
			await tab.storage.flush();
			expect(updates.map(({ document }) => document.name)).toEqual(["Second", "Second", "Third"]);
			expect(updates[1]).toEqual(updates[0]);
			expect(updates[2]?.base?.name).toBe("Second");
		}
		tab.storage.close();
	});

	test("a refused change does not hold back the one that corrects it", async () => {
		const workspace = record("First");
		const { client, state, stored } = server(workspace);
		const tab = open(client);
		await tab.storage.refresh();
		state.answer = async () => { throw { kind: "validation", message: "too large" }; };
		tab.set({ ...workspace, name: "Too large" });
		await tab.storage.flush();
		state.answer = null;
		tab.set({ ...workspace, name: "Small" });
		await tab.storage.flush();
		expect(stored.get(workspace.id)?.name).toBe("Small");
		tab.storage.close();
	});

	test("a workspace deleted after its creation had no answer is deleted on the server", async () => {
		const workspace = record("First");
		const { client, state, stored } = server();
		const tab = open(client);
		await tab.storage.refresh();
		state.answer = async ({ id, document }) => {
			stored.set(id, document);
			throw { kind: "network", message: "the answer was lost" };
		};
		tab.set(workspace);
		await tab.storage.flush();
		tab.set();
		await tab.storage.flush();
		expect(stored.size).toBe(0);
		tab.storage.close();
	});

	test("an edit during a conflicting creation does not replace the other device's version", async () => {
		const workspace = record("First");
		const { client, state, updates } = server();
		const tab = open(client);
		await tab.storage.refresh();
		state.answer = async () => {
			tab.set({ ...workspace, name: "Newer" });
			return { outcome: "conflict", document: { ...json(workspace), name: "Theirs" } };
		};
		tab.set(workspace);
		await tab.storage.flush();
		expect(tab.shown()[0]?.name).toBe("Newer");
		state.answer = async () => ({ outcome: "conflict", document: { ...json(workspace), name: "Theirs" } });
		await tab.storage.flush();
		expect(updates[1]?.base).toBeNull();
		expect(tab.shown()[0]?.name).toBe("Theirs");
		expect(tab.seen.lost).toHaveLength(1);
		tab.storage.close();
	});

	test("a document this version cannot read is hidden, never deleted", async () => {
		const workspace = record("First");
		const { client, calls, stored } = server(workspace);
		stored.set("newer", { id: "newer", name: "Newer" });
		const tab = open(client);
		await tab.storage.refresh();
		expect(tab.shown().map(({ name }) => name)).toEqual(["First"]);
		tab.set();
		await tab.storage.flush();
		expect([...stored.keys()]).toEqual(["newer"]);
		expect(calls.filter((command) => command === "delete_my_workspace")).toHaveLength(1);
		tab.storage.close();
	});

	test("a closed storage sends nothing more, so the next person's session never saves it", async () => {
		const workspace = record("First");
		const { client, updates } = server();
		const tab = open(client);
		await tab.storage.refresh();
		tab.set(workspace);
		tab.storage.close();
		await tab.storage.flush();
		expect(updates).toEqual([]);
	});
});
