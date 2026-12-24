import { describe, expect, test } from "bun:test";
import { get } from "svelte/store";
import {
	createWorkspaceStore,
	readPersistedWorkspaces,
	writePersistedWorkspaces,
} from "../src/features/workspaces/workspaceStore";
import { storageSaveError } from "../src/lib/storage-save-error";
import type { ResourceSummary } from "../src/lib/types";
import {
	createSavedPortForward,
	createWorkspaceRecord,
} from "../src/lib/workspace-model";

function makeStorage() {
	const values = new Map<string, string>();
	let writes = 0;
	return {
		getItem: (key: string) => values.get(key) ?? null,
		setItem: (key: string, value: string) => {
			writes += 1;
			values.set(key, value);
		},
		writeCount: () => writes,
	};
}

function persistedWorkspaces(storage: ReturnType<typeof makeStorage>) {
	return JSON.parse(storage.getItem("kubecove-workspaces") ?? "{}").state
		.workspaces;
}

function resource(name: string): ResourceSummary {
	return {
		cluster: "kind-dev",
		namespace: "default",
		kind: "Deployment",
		apiVersion: "apps/v1",
		name,
		age: "1h",
		health: "healthy",
	};
}

describe("svelte workspace store", () => {
	test("reads existing persisted workspaces", () => {
		const storage = makeStorage();
		const workspace = createWorkspaceRecord(
			{
				name: "Ops",
				clusterContext: "kind-dev",
				namespaces: ["default"],
			},
			"2026-06-16T12:00:00.000Z",
		);
		writePersistedWorkspaces([workspace], storage);

		const store = createWorkspaceStore(storage);

		expect(get(store.workspaces).map((item) => item.id)).toEqual([workspace.id]);
		expect(readPersistedWorkspaces(storage)).toEqual([workspace]);
	});

	test("create, edit, and delete keep workspace storage shape", () => {
		const storage = makeStorage();
		const store = createWorkspaceStore(storage);

		const workspace = store.createWorkspace({
			name: "Ops",
			clusterContext: "kind-dev",
			clusterContexts: ["kind-prod"],
			namespaces: ["payments", "default"],
		});

		expect(persistedWorkspaces(storage)[0]).toMatchObject({
			id: workspace.id,
			name: "Ops",
			scope: {
				clusterContext: "kind-dev",
				namespaces: ["default", "payments"],
			},
			portForwards: [],
		});

		store.updateWorkspace(workspace.id, {
			name: "Ops 2",
			clusterContext: "kind-prod",
			namespaces: ["apps"],
		});

		expect(persistedWorkspaces(storage)[0]).toMatchObject({
			id: workspace.id,
			name: "Ops 2",
			scope: {
				clusterContext: "kind-prod",
				namespaces: ["apps"],
			},
		});

		store.deleteWorkspace(workspace.id);

		expect(persistedWorkspaces(storage)).toEqual([]);
	});

	test("updates saved port-forward status in workspace storage", () => {
		const storage = makeStorage();
		const portForward = createSavedPortForward({
			clusterContext: "kind-dev",
			namespace: "default",
			serviceName: "api",
			servicePort: 8080,
		});
		const workspace = {
			...createWorkspaceRecord({
				name: "Ops",
				clusterContext: "kind-dev",
				namespaces: ["default"],
			}),
			portForwards: [portForward],
		};
		writePersistedWorkspaces([workspace], storage);
		const store = createWorkspaceStore(storage);
		const portForwardId = workspace.portForwards[0].id;

		store.updateSavedPortForward(workspace.id, portForwardId, {
			lastStatus: "listening",
			lastStartedAt: "2026-06-18T09:00:00.000Z",
		});

		expect(persistedWorkspaces(storage)[0].portForwards[0]).toMatchObject({
			id: portForwardId,
			lastStatus: "listening",
			lastStartedAt: "2026-06-18T09:00:00.000Z",
			serviceName: "api",
		});
	});

	test("persists validated workspace-local RBAC reviews", () => {
		const storage = makeStorage();
		const store = createWorkspaceStore(storage);
		const workspace = store.createWorkspace({
			name: "Ops",
			clusterContext: "kind-dev",
			namespaces: [],
		});
		const review = {
			clusterContext: "kind-dev",
			objectKey: "Roles:Role:team:reader",
			evidenceFingerprint: "rbac-v1-abc123",
			disposition: "expected" as const,
			note: "Platform controller access",
			reviewedAt: "2026-08-24T10:00:00.000Z",
		};

		store.updateRbacReviews(workspace.id, () => [review]);

		expect(readPersistedWorkspaces(storage)[0]?.rbacReviews).toEqual([review]);
	});

	test("drops malformed persisted RBAC reviews", () => {
		const storage = makeStorage();
		const workspace = createWorkspaceRecord({
			name: "Ops",
			clusterContext: "kind-dev",
			namespaces: [],
		});
		storage.setItem("kubecove-workspaces", JSON.stringify({
			state: {
				workspaces: [{
					...workspace,
					rbacReviews: [{
						clusterContext: "kind-dev",
						objectKey: "Roles:Role:team:reader",
						evidenceFingerprint: "raw-policy-data",
						disposition: "trusted",
						note: "",
						reviewedAt: "not-a-date",
					}],
				}],
			},
		}));

		expect(readPersistedWorkspaces(storage)[0]?.rbacReviews).toEqual([]);
	});

	test("adds and deletes saved port-forwards in workspace storage", () => {
		const storage = makeStorage();
		const store = createWorkspaceStore(storage);
		const workspace = store.createWorkspace({
			name: "Ops",
			clusterContext: "kind-dev",
			namespaces: ["default"],
		});

		store.saveSavedPortForward(workspace.id, {
			clusterContext: "kind-dev",
			namespace: "default",
			serviceName: "api",
			servicePort: 8080,
			label: "API",
		});

		const saved = persistedWorkspaces(storage)[0].portForwards[0];
		expect(saved).toMatchObject({
			clusterContext: "kind-dev",
			namespace: "default",
			serviceName: "api",
			servicePort: 8080,
			label: "API",
			lastStatus: "idle",
		});

		store.deleteSavedPortForward(workspace.id, saved.id);

		expect(persistedWorkspaces(storage)[0].portForwards).toEqual([]);
	});

	test("persists explicit namespace, application, and resource entry points", () => {
		const storage = makeStorage();
		const store = createWorkspaceStore(storage);
		const workspace = store.createWorkspace({
			name: "Ops",
			clusterContext: "kind-dev",
			namespaces: ["default"],
		});

		store.recordRecentNamespace(workspace.id, "kind-dev", "default");
		store.recordRecentApplication(workspace.id, "kind-dev", "checkout", "argocd");
		store.recordRecentResource(workspace.id, resource("api"));

		expect(persistedWorkspaces(storage)[0].entryPoints.recent).toMatchObject([
			{ kind: "resource", name: "api", resourceKind: "Deployment" },
			{ kind: "app", name: "checkout", namespace: "argocd" },
			{ kind: "namespace", name: "default", namespace: "default" },
		]);
	});

	test("does not persist or update timestamps when reconciliation is unchanged", () => {
		const storage = makeStorage();
		const store = createWorkspaceStore(storage);
		const workspace = store.createWorkspace({
			name: "Ops",
			clusterContext: "kind-dev",
			namespaces: ["default"],
		});
		store.togglePinnedResource(workspace.id, resource("api"));
		const before = get(store.workspaces)[0];
		const writesBefore = storage.writeCount();
		let notifications = 0;
		const unsubscribe = store.subscribe(() => {
			notifications += 1;
		});
		const notificationsBefore = notifications;

		store.reconcileEntryPoints(
			workspace.id,
			[resource("api")],
			[
				{
					clusterContext: "kind-dev",
					requests: [{ kind: "Deployment", namespace: "default" }],
				},
			],
		);

		unsubscribe();
		expect(notifications).toBe(notificationsBefore);
		expect(storage.writeCount()).toBe(writesBefore);
		expect(get(store.workspaces)[0]).toBe(before);
		expect(get(store.workspaces)[0].updatedAt).toBe(before.updatedAt);
	});

	test("prunes covered missing resources while retaining out-of-scope identities", () => {
		const storage = makeStorage();
		const store = createWorkspaceStore(storage);
		const workspace = store.createWorkspace({
			name: "Ops",
			clusterContext: "kind-dev",
			namespaces: ["default"],
		});
		store.togglePinnedResource(workspace.id, resource("missing"));
		store.togglePinnedResource(
			workspace.id,
			{ ...resource("payments-api"), namespace: "payments" },
		);

		store.reconcileEntryPoints(
			workspace.id,
			[],
			[
				{
					clusterContext: "kind-dev",
					requests: [{ kind: "Deployment", namespace: "default" }],
				},
			],
		);

		expect(persistedWorkspaces(storage)[0].entryPoints.pinned).toMatchObject([
			{ name: "payments-api", namespace: "payments" },
		]);
	});

	test("deleting selected workspace clears selected placeholder", () => {
		const store = createWorkspaceStore(makeStorage());
		const workspace = store.createWorkspace({
			name: "Ops",
			clusterContext: "kind-dev",
			namespaces: [],
		});

		expect(get(store.selectedWorkspace)?.id).toBe(workspace.id);

		store.deleteWorkspace(workspace.id);

		expect(get(store.selectedWorkspace)).toBeNull();
		expect(get(store.selectedWorkspaceId)).toBeNull();
	});

	test("openWorkspace selects existing workspace and clears missing handoff ids", () => {
		const store = createWorkspaceStore(makeStorage());
		const first = store.createWorkspace({
			name: "Ops",
			clusterContext: "kind-dev",
			namespaces: [],
		});
		const second = store.createWorkspace({
			name: "Prod",
			clusterContext: "kind-prod",
			namespaces: ["payments"],
		});

		store.openWorkspace(first.id);

		expect(get(store.selectedWorkspaceId)).toBe(first.id);
		expect(get(store.selectedWorkspace)?.name).toBe("Ops");

		store.openWorkspace("missing-workspace");

		expect(get(store.selectedWorkspaceId)).toBeNull();
		expect(get(store.selectedWorkspace)).toBeNull();
		expect(get(store.workspaces).map((workspace) => workspace.id)).toEqual([
			second.id,
			first.id,
		]);
	});

	describe("two tabs on one storage", () => {
		const input = (name: string) => ({ name, clusterContext: "kind-dev", namespaces: ["default"] });
		function openTabs() {
			const storage = makeStorage();
			const shared = createWorkspaceRecord(input("Shared"));
			writePersistedWorkspaces([shared], storage);
			return { storage, shared, tabA: createWorkspaceStore(storage), tabB: createWorkspaceStore(storage) };
		}

		test("opening a resource keeps a workspace the other tab created", () => {
			const { storage, shared, tabA, tabB } = openTabs();
			const created = tabA.createWorkspace(input("New"));

			tabB.recordRecentResource(shared.id, resource("api"));

			expect(readPersistedWorkspaces(storage).map((item) => item.id)).toEqual([created.id, shared.id]);
		});

		test("both tabs' changes to one workspace are kept", () => {
			const { storage, shared, tabA, tabB } = openTabs();
			tabA.saveSavedPortForward(shared.id, { clusterContext: "kind-dev", namespace: "default", serviceName: "api", servicePort: 80 });
			tabB.updateNamedViews(shared.id, (stored) => [...stored, { id: "view" }]);
			tabA.updateWorkspace(shared.id, input("Renamed"));
			tabB.togglePinnedResource(shared.id, resource("api"));

			const [saved] = readPersistedWorkspaces(storage);
			expect(saved).toMatchObject({ name: "Renamed", namedViews: [{ id: "view" }] });
			expect(saved?.portForwards).toHaveLength(1);
			expect(saved?.entryPoints?.pinned).toHaveLength(1);
		});

		test("a refresh follows the other tab but keeps the open workspace in its scope", () => {
			const { shared, tabA, tabB } = openTabs();
			tabB.openWorkspace(shared.id);
			tabA.createWorkspace(input("New"));
			tabA.updateWorkspace(shared.id, input("Renamed"));
			tabB.refreshFromStorage();
			expect(get(tabB.workspaces)).toHaveLength(2);
			expect(get(tabB.selectedWorkspace)?.name).toBe("Renamed");
			expect(get(tabB.selectedWorkspaceNotice)).toBeNull();

			tabA.updateWorkspace(shared.id, { ...input("Renamed"), clusterContext: "kind-prod" });
			tabB.refreshFromStorage();
			expect(get(tabB.selectedWorkspace)?.scope.clusterContext).toBe("kind-dev");
			expect(get(tabB.selectedWorkspaceNotice)).toContain("scope");

			tabB.recordRecentResource(shared.id, resource("api"));
			tabA.refreshFromStorage();
			expect(get(tabA.workspaces).find((item) => item.id === shared.id)?.scope.clusterContext).toBe("kind-prod");
		});

		test("a workspace deleted in the other tab stays open and is not saved again", () => {
			const { storage, shared, tabA, tabB } = openTabs();
			tabB.openWorkspace(shared.id);
			tabA.deleteWorkspace(shared.id);

			tabB.recordRecentResource(shared.id, resource("api"));
			tabB.togglePinnedResource(shared.id, resource("api"));
			expect(() => tabB.updateNamedViews(shared.id, (stored) => stored)).toThrow();
			tabB.refreshFromStorage();

			expect(readPersistedWorkspaces(storage)).toEqual([]);
			expect(get(tabB.selectedWorkspace)?.id).toBe(shared.id);
			expect(get(tabB.selectedWorkspaceNotice)).toContain("deleted");
		});

		test("a save that the stored workspace cannot hold is refused", () => {
			const { storage, shared, tabA, tabB } = openTabs();
			const forward = { clusterContext: "kind-dev", namespace: "default", serviceName: "api", servicePort: 80 };
			tabA.updateWorkspace(shared.id, { ...input("Shared"), clusterContext: "kind-prod" });
			expect(() => tabB.saveSavedPortForward(shared.id, forward)).toThrow("kind-dev");

			tabA.deleteWorkspace(shared.id);
			expect(() => tabB.saveSavedPortForward(shared.id, forward)).toThrow("deleted");
			expect(() => tabB.updateRbacReviews(shared.id, (stored) => stored)).toThrow("deleted");
			expect(() => tabB.updateSavedPortForward(shared.id, "forward", { lastStatus: "error" })).not.toThrow();
			expect(readPersistedWorkspaces(storage)).toEqual([]);
		});

		test("a save elsewhere is not a scope change for the tab that created the workspace", () => {
			const { storage, tabA } = openTabs();
			const created = tabA.createWorkspace(input("New"));
			createWorkspaceStore(storage).togglePinnedResource(created.id, resource("api"));
			tabA.refreshFromStorage();
			expect(get(tabA.selectedWorkspaceNotice)).toBeNull();
			expect(get(tabA.selectedWorkspace)?.entryPoints?.pinned).toHaveLength(1);
		});

		test("moving a forward to a context the other tab removed keeps the forward as it was", () => {
			const { storage, shared, tabA, tabB } = openTabs();
			tabA.updateWorkspace(shared.id, { ...input("Shared"), clusterContexts: ["kind-dev", "kind-prod"] });
			tabA.saveSavedPortForward(shared.id, { clusterContext: "kind-dev", namespace: "default", serviceName: "api", servicePort: 80 });
			const before = readPersistedWorkspaces(storage)[0]?.portForwards ?? [];
			tabA.updateWorkspace(shared.id, input("Shared"));

			tabB.updateSavedPortForward(shared.id, before[0]?.id ?? "", { clusterContext: "kind-prod", servicePort: 81 });

			expect(before).toHaveLength(1);
			expect(readPersistedWorkspaces(storage)[0]?.portForwards).toEqual(before);
		});

		test("a new cluster group name is not a scope change", () => {
			const { shared, tabA, tabB } = openTabs();
			const group = { ...input("Shared"), clusterContexts: ["kind-dev", "kind-prod"] };
			tabA.updateWorkspace(shared.id, group);
			tabB.refreshFromStorage();
			tabB.openWorkspace(shared.id);
			tabA.updateWorkspace(shared.id, { ...group, clusterGroupName: "Renamed" });
			tabB.refreshFromStorage();
			expect(get(tabB.selectedWorkspaceNotice)).toBeNull();
			expect(get(tabB.selectedWorkspace)?.scope.clusterGroup?.name).toBe("Renamed");
		});

		test("an unreadable list leaves this tab's own, and the next change repairs it", () => {
			const { storage, shared, tabB } = openTabs();
			for (const broken of ["{", "{}"]) {
				storage.setItem("kubecove-workspaces", broken);
				tabB.refreshFromStorage();
				expect(get(tabB.workspaces).map((item) => item.id)).toEqual([shared.id]);
			}
			tabB.togglePinnedResource(shared.id, resource("api"));
			expect(readPersistedWorkspaces(storage).map((item) => item.id)).toEqual([shared.id]);
		});
	});

	test("full storage reports a rejected change but does not stop navigation", () => {
		const storage = makeStorage();
		const store = createWorkspaceStore(storage);
		const workspace = store.createWorkspace({ name: "Ops", clusterContext: "kind-dev", namespaces: [] });
		storage.setItem = () => { throw new Error("QuotaExceededError"); };
		storageSaveError.set("");

		expect(() => store.recordRecentResource(workspace.id, resource("api"))).not.toThrow();
		expect(get(storageSaveError)).toBe("");
		expect(() => store.deleteWorkspace(workspace.id)).toThrow();
		const messages: string[] = [];
		const unsubscribe = storageSaveError.subscribe((message) => messages.push(message));
		expect(() => store.deleteWorkspace(workspace.id)).toThrow();
		unsubscribe();
		expect(messages).toEqual([expect.stringContaining("not saved"), "", expect.stringContaining("not saved")]);
		expect(get(store.workspaces)).toHaveLength(1);
	});
});
