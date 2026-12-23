import { afterEach, beforeEach, describe, expect, test } from "bun:test";
import {
	decodePathStateSnapshot,
	defaultPathStateSnapshot,
	PATH_STATE_SESSION_KEY,
	type PathStateSnapshot,
	type PathStateWorkspaceSnapshot,
	parsePathStateHash,
	pathForPathState,
	readPathState,
	resourceRefFromSummary,
	resourceSummaryFromRef,
	sanitizePathStateSnapshot,
	writePathState,
} from "../src/lib/path-state";
import type { ResourceSummary } from "../src/lib/types";

function makeStorage(): Storage {
	const values = new Map<string, string>();
	return {
		get length() {
			return values.size;
		},
		clear: () => values.clear(),
		getItem: (key) => values.get(key) ?? null,
		key: (index) => Array.from(values.keys())[index] ?? null,
		removeItem: (key) => values.delete(key),
		setItem: (key, value) => values.set(key, value),
	} satisfies Storage;
}

const originalWindow = Object.getOwnPropertyDescriptor(globalThis, "window");

type FakeWindow = {
	sessionStorage: Storage;
	location: { hash: string };
	history: {
		replaceState: (_data: null, _title: string, url?: string | URL | null) => void;
	};
};

function installWindow(hash = "") {
	const fakeWindow: FakeWindow = {
		sessionStorage: makeStorage(),
		location: { hash },
		history: {
			replaceState: (_data, _title, url) => {
				fakeWindow.location.hash = String(url ?? "");
			},
		},
	};
	Object.defineProperty(globalThis, "window", {
		configurable: true,
		value: fakeWindow,
	});
	return fakeWindow;
}

beforeEach(() => {
	installWindow();
});

afterEach(() => {
	// A window defined as undefined breaks modules that check `"window" in globalThis`.
	if (originalWindow) Object.defineProperty(globalThis, "window", originalWindow);
	else Reflect.deleteProperty(globalThis, "window");
});

function workspaceSnapshot(
	overrides: Partial<PathStateWorkspaceSnapshot> = {},
): PathStateWorkspaceSnapshot {
	return {
		workspaceId: "workspace-1",
		viewMode: "resources",
		selectedNode: { type: "kind", section: "workloads", namespace: "prod", kind: "Pod" },
		expandedSections: ["section::workloads"],
		resourceInitialSearch: "",
		resourceInitialGitOpsFilter: "",
		resourceInitialHealthFilter: "all",
		resourceNamespaceOverride: null,
		namedView: null,
		focusedResource: null,
		restoreTargetResource: null,
		targetHelmRelease: null,
		targetGitOpsApplication: null,
		resources: null,
		detail: null,
		surfaces: null,
		...overrides,
	};
}

function snapshot(
	overrides: Partial<PathStateSnapshot> = {},
): PathStateSnapshot {
	return {
		version: 1,
		runtime: "svelte",
		launcherView: "workspaces",
		workspace: workspaceSnapshot(),
		...overrides,
	};
}

describe("path state", () => {
	test("writes readable hash and reads session snapshot", () => {
		const state = snapshot({
			workspace: workspaceSnapshot({
				resources: {
					selectedNamespaces: ["prod"],
					selectedKinds: ["Pod"],
					contextFilter: [],
					search: "api",
					gitOpsFilter: "argo:Application::checkout",
					healthFilter: "degraded",
					sortColumn: "age",
					sortDesc: true,
					pageIndex: 2,
					scopeEditorOpen: true,
					collapsedGroups: ["gitops:checkout"],
					topologyMode: "networkFlow",
					selectedTopologyNodeId: "pod:api",
					mapPanelOpen: true,
					tablePanelOpen: false,
				},
			}),
		});

		writePathState(state);

		expect(window.location.hash).toBe("#/workspace/workspace-1/resources");
		expect(window.sessionStorage.getItem(PATH_STATE_SESSION_KEY)).toContain("workspace-1");
		expect(readPathState()).toEqual(state);
	});

	test("parses coarse hash routes", () => {
		expect(pathForPathState(defaultPathStateSnapshot("settings"))).toBe("#/settings");
		expect(parsePathStateHash("#/workspaces")).toEqual(defaultPathStateSnapshot("workspaces"));
		expect(parsePathStateHash("#/workspace/dev%20box/helm")?.workspace).toMatchObject({
			workspaceId: "dev box",
			viewMode: "helm",
		});
	});

	test("falls back on invalid input", () => {
		expect(decodePathStateSnapshot("{")).toBeNull();
		expect(sanitizePathStateSnapshot({ version: 1, runtime: "legacy" })).toBeNull();

		installWindow("#/settings").sessionStorage.setItem(PATH_STATE_SESSION_KEY, "{");
		expect(readPathState()).toEqual(defaultPathStateSnapshot("settings"));
	});

	test("ignores malformed hash escapes and restores the saved session", () => {
		const saved = snapshot();
		for (const hash of [
			"#/workspace/%E0%A4%A/resources",
			"#/workspace/workspace-1/%",
		]) {
			const fakeWindow = installWindow(hash);
			fakeWindow.sessionStorage.setItem(PATH_STATE_SESSION_KEY, JSON.stringify(saved));

			expect(parsePathStateHash(hash)).toBeNull();
			expect(readPathState()).toEqual(saved);
		}
	});

	test("defaults missing and invalid restored resource scopes to table-first", () => {
		for (const resources of [{}, { mapPanelOpen: "true" }, { mapPanelOpen: 1 }]) {
			const safe = sanitizePathStateSnapshot({
				...snapshot(),
				workspace: { ...workspaceSnapshot(), resources },
			});

			expect(safe?.workspace?.resources?.mapPanelOpen).toBe(false);
			expect(safe?.workspace?.resources?.tablePanelOpen).toBe(true);
		}
	});

	test("round-trips resource identity only", () => {
		const resource: ResourceSummary = {
			cluster: "kind-dev",
			kind: "Deployment",
			name: "api",
			namespace: "prod",
			age: "4d",
			health: "healthy",
			apiVersion: "apps/v1",
			group: "apps",
			version: "v1",
			plural: "deployments",
			namespaced: true,
			dynamic: true,
			status: "Available",
			ready: "3/3",
		};

		const ref = resourceRefFromSummary(resource);
		expect(ref).toEqual({
			cluster: "kind-dev",
			kind: "Deployment",
			name: "api",
			namespace: "prod",
			apiVersion: "apps/v1",
			group: "apps",
			version: "v1",
			plural: "deployments",
			namespaced: true,
			dynamic: true,
		});
		expect(resourceSummaryFromRef(ref)).toMatchObject({
			cluster: "kind-dev",
			kind: "Deployment",
			name: "api",
			namespace: "prod",
			health: "unknown",
		});
	});

	test("strips unsafe and fetched payload fields", () => {
		const safe = sanitizePathStateSnapshot({
			version: 1,
			runtime: "svelte",
			launcherView: "workspaces",
			commandPaletteOpen: true,
			workspace: {
				...workspaceSnapshot(),
				focusedResource: {
					cluster: "kind-dev",
					kind: "Pod",
					name: "api-0",
					namespace: "prod",
					yaml: "secret",
					status: "Running",
				},
				detail: {
					activeTab: "yaml",
					logLines: ["secret log"],
					yamlDraft: "secret draft",
					yamlViewMode: "applyClean",
					yamlEncoding: "kyaml",
				},
				resources: {
					selectedNamespaces: ["prod"],
					selectedKinds: ["Pod"],
					contextFilter: [],
					error: "boom",
					fetchedRows: [{ name: "api-0" }],
				},
			},
		});

		expect(safe?.workspace?.focusedResource).toEqual({
			cluster: "kind-dev",
			kind: "Pod",
			name: "api-0",
			namespace: "prod",
		});
		expect(safe?.workspace?.detail).toMatchObject({
			activeTab: "yaml",
			yamlViewMode: "applyClean",
			yamlEncoding: "kyaml",
		});
		expect("yamlDraft" in (safe?.workspace?.detail ?? {})).toBe(false);
		expect("logLines" in (safe?.workspace?.detail ?? {})).toBe(false);
		expect("fetchedRows" in (safe?.workspace?.resources ?? {})).toBe(false);
	});

	test("restores only safe RBAC cockpit state", () => {
		const safe = sanitizePathStateSnapshot({
			...snapshot(),
			workspace: workspaceSnapshot({
				viewMode: "rbac",
				selectedNode: { type: "kind", section: "rbac", kind: "Bindings" },
				surfaces: {
					incidentFilter: "all",
					helmSearch: "",
					selectedHelmRelease: null,
					selectedGitOpsApplication: null,
					rbac: {
						riskBucket: "unknown",
						selectedObjectKey: "RoleBinding:prod:readers",
						search: "oidc:admins",
						identity: { kind: "group", group: "oidc:admins" },
						verifierResult: { outcome: "allowed" },
					},
				},
			}),
		});

		expect(safe?.workspace?.surfaces?.rbac).toEqual({
			riskBucket: "unknown",
			selectedObjectKey: "RoleBinding:prod:readers",
		});
		expect(safe?.workspace?.selectedNode).toEqual({
			type: "kind",
			section: "rbac",
			kind: "Bindings",
		});
		expect(safe?.workspace?.surfaces?.rbac).not.toHaveProperty("search");
		expect(safe?.workspace?.surfaces?.rbac).not.toHaveProperty("identity");
		expect(safe?.workspace?.surfaces?.rbac).not.toHaveProperty("verifierResult");
	});
});
