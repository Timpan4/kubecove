// Failure modes: a view opens on a wider scope than it was saved with; an older or
// newer stored document loses views; a lost context, namespace or kind is not reported.
import { describe, expect, test } from "bun:test";
import { namedViewResults, namesView, viewsFirst } from "../src/features/command-palette/named-views";
import { currentQuestion, viewChanged } from "../src/features/named-views/current-question";
import { namedViewNotices } from "../src/features/named-views/named-view-notices";
import { createWorkspaceStore } from "../src/features/workspaces/workspaceStore";
import { createWorkspaceNavigation, navigateWorkspace, workspaceNavigationSnapshot } from "../src/app/svelte/workspaceNavigation";
import {
	addNamedView, deleteNamedView, type NamedView, namedViewContexts, namedViewNameError, namespacesInWorkspace, parseNamedView, readNamedViews, renameNamedView,
} from "../src/lib/named-views";
import { sanitizePathStateSnapshot, type PathStateResourceBrowserState } from "../src/lib/path-state";
import { isRecord } from "../src/lib/type-guards";
import type { DiscoveredResourceKind } from "../src/lib/types";
import { createWorkspaceRecord } from "../src/lib/workspace-model";

const widget: DiscoveredResourceKind = { group: "example.test", version: "v1", apiVersion: "example.test/v1", kind: "Widget", plural: "widgets", shortNames: [], namespaced: true };
const view: NamedView = {
	id: "one", name: "Restarts", search: "restarts>=3", kinds: ["Pod", "Node", widget], sort: { column: "age", desc: true },
	health: "restarted", gitOpsOwner: null, contexts: ["prod"], allNamespaces: false, namespaces: ["payments"],
};
const future = { id: "two", name: "Later", layout: "board" };

describe("named views", () => {
	test("reads back exactly what was saved", () => {
		const [stored] = addNamedView([], view);
		expect(parseNamedView(JSON.parse(JSON.stringify(stored)))).toEqual(view);
		// The last is the longest name the backend keeps.
		for (const column of ["printer:integer:Replicas", "printer:date:Not after: UTC", `printer:boolean:${"🧭".repeat(64)}…`] as const) {
			const declared = { ...view, sort: { column, desc: true } };
			expect(parseNamedView(JSON.parse(JSON.stringify(addNamedView([], declared)[0])))).toEqual(declared);
		}
	});

	test("rejects entries that would open on another scope", () => {
		for (const broken of [
			{ ...view, namespaces: [] }, { ...view, allNamespaces: true }, { ...view, allNamespaces: undefined, namespaces: [] },
			{ ...view, contexts: [] }, { ...view, kinds: [] }, { ...view, kinds: ["Pod", "Gone"] }, { ...view, health: "new" }, { ...view, sort: { column: "printer:integer:", desc: false } }, { ...view, sort: { column: "printer:list:Size", desc: false } }, { ...view, namespaces: ["a", 1] },
		]) expect(parseNamedView(broken)).toBeNull();
		expect(parseNamedView({ ...view, allNamespaces: true, namespaces: [] })?.allNamespaces).toBe(true);
	});

	test("keeps entries and fields from a newer version through a rename and a delete", () => {
		const [saved] = addNamedView([], view);
		if (!isRecord(saved)) throw new Error("The saved view is not an object");
		const stored = [future, { ...saved, colour: "red" }];
		expect(readNamedViews(stored).unsupported).toBe(1);
		const renamed = renameNamedView(stored, "one", " Crash loops ");
		expect(renamed).toEqual([future, { ...stored[1], name: "Crash loops" }]);
		expect(deleteNamedView(renamed, "one")).toEqual([future]);
	});

	test("a change never reaches another entry with the same ID", () => {
		const hidden = { ...future, id: "one" };
		const [copy] = addNamedView([], view);
		if (!isRecord(copy)) throw new Error("The saved view is not an object");
		const twin = { ...copy, name: "Twin" };
		const stored = [hidden, ...addNamedView([], view), twin];
		expect(readNamedViews(stored)).toEqual({ views: [view], unsupported: 2 });
		const renamed = renameNamedView(stored, "one", "Crash loops");
		expect(renamed).toEqual([hidden, ...addNamedView([], { ...view, name: "Crash loops" }), twin]);
		expect(deleteNamedView(renamed, "one")).toEqual([hidden, twin]);
	});

	test("names are unique, short and not blank", () => {
		expect(namedViewNameError("  ", [view])).toBe("Enter a name.");
		expect(namedViewNameError("restarts", [view])).toBe('A view named "restarts" already exists.');
		expect(namedViewNameError("restarts", [{ ...view, name: " Restarts " }])).toBe('A view named "restarts" already exists.');
		expect(namedViewNameError("RESTARTS", [view], "one")).toBeNull();
		expect(namedViewNameError("x".repeat(81), [])).toBe("Use at most 80 characters.");
	});

	test("reports what a view can no longer show", () => {
		const evidence = {
			workspaceContexts: ["prod"], contextFilter: [], temporaryContext: null, workspaceNamespaces: [], namespaceNames: new Map([["prod", { failed: false, names: new Set(["default"]) }]]),
			selectedNamespaces: ["payments"], customResourcesEnabled: false, servedKinds: [], ownerMissing: true, lostSortColumn: "Size",
		};
		expect(namedViewNotices({ ...view, contexts: ["prod", "old"] }, evidence)).toEqual([
			'Context "old" is not in this workspace, so its resources are not shown.',
			'Namespace "payments" was not found.',
			"Custom Resources are off, so Widget was not read.",
			"No row that was read has the saved GitOps owner.",
			'No row that was read has the column "Size", so rows are sorted by name.',
		]);
		expect(namedViewNotices(view, { ...evidence, ownerMissing: false, lostSortColumn: null, customResourcesEnabled: true, namespaceNames: new Map([["prod", { failed: true, names: null }]]) })).toEqual([
			'Namespace "payments" could not be checked, because the namespace list could not be read.', "Kind Widget was not found.",
		]);
		const limited = { ...evidence, ownerMissing: false, lostSortColumn: null, customResourcesEnabled: true, servedKinds: null, workspaceNamespaces: ["default", "operations"] };
		expect(namedViewNotices(view, limited)).toEqual(['Namespace "payments" is not in this workspace, so its resources are not shown.']);
		expect(namedViewNotices({ ...view, allNamespaces: true, namespaces: [] }, { ...limited, selectedNamespaces: [] })).toEqual([
			"This workspace is limited to default, operations, so other namespaces are not shown.",
		]);
		const away = { context: "staging", savedContexts: ["prod", "staging"] };
		expect(namedViewNotices({ ...view, contexts: ["prod", "old"] }, { ...limited, workspaceContexts: ["staging"], temporaryContext: away, selectedNamespaces: ["default"] })).toEqual([
			'Context "prod" is not shown while the workspace is switched to "staging", so its resources are not shown.',
			'Context "old" is not in this workspace, so its resources are not shown.',
		]);
		// The rows follow the context filter, which can have changed since the view opened.
		const both = { ...evidence, ownerMissing: false, lostSortColumn: null, customResourcesEnabled: true, servedKinds: null, workspaceContexts: ["prod", "staging"], namespaceNames: new Map([
			["prod", { failed: false, names: new Set(["default"]) }], ["staging", { failed: false, names: new Set(["payments"]) }],
		]) };
		expect(namedViewNotices(view, { ...both, contextFilter: ["prod"] })).toEqual(['Namespace "payments" was not found.']);
		for (const contextFilter of [["staging"], []]) expect(namedViewNotices(view, { ...both, contextFilter })).toEqual([]);
		expect(namedViewContexts(view, ["other"])).toEqual({ available: [], missing: ["prod"] });
	});

	test("an opened view never reads outside the workspace's namespaces", () => {
		expect(namespacesInWorkspace([], [])).toEqual([]);
		expect(namespacesInWorkspace(["payments"], [])).toEqual(["payments"]);
		expect(namespacesInWorkspace([], ["operations"])).toEqual(["operations"]);
		expect(namespacesInWorkspace(["operations", "payments"], ["default", "operations"])).toEqual(["operations"]);
		// An empty list would read every namespace.
		expect(namespacesInWorkspace(["payments"], ["operations"])).toBeNull();
	});
});

const browser: PathStateResourceBrowserState = {
	selectedNamespaces: [], selectedKinds: ["Pod", "Node"], contextFilter: ["prod"], search: " age<2h ", gitOpsFilter: "", healthFilter: "all",
	sortColumn: "name", sortDesc: false, pageIndex: 0, scopeEditorOpen: false, collapsedGroups: [], topologyMode: "ownership",
	selectedTopologyNodeId: null, mapPanelOpen: true, tablePanelOpen: true,
};

test("the current question names its scope, and is not saved when it cannot be reopened", () => {
	const source = { browser, contexts: ["prod", "staging"], namespaceLimits: [], applicationFocused: false, temporaryContext: false, kindsIncomplete: false };
	expect(currentQuestion(source).question).toMatchObject({ contexts: ["prod"], allNamespaces: true, namespaces: [], search: "age<2h" });
	expect(currentQuestion({ ...source, namespaceLimits: ["operations"] }).question).toMatchObject({ allNamespaces: false, namespaces: ["operations"] });
	expect(currentQuestion({ ...source, browser: { ...browser, contextFilter: [] } }).question?.contexts).toEqual(["prod", "staging"]);
	expect(currentQuestion({ ...source, browser: { ...browser, search: "age<2x" } }).blocked).toBe("Fix the search filter to save a view.");
	expect(currentQuestion({ ...source, temporaryContext: true }).question).toBeNull();
	expect(currentQuestion({ ...source, browser: null }).question).toBeNull();
	// "All kinds" would be saved without the custom kinds that are still unknown.
	expect(currentQuestion({ ...source, kindsIncomplete: true }).question).toBeNull();
});

test("only the user's own edits change an opened view", () => {
	const own = { search: "restarts>=3", selectedKinds: [widget, "Node", "Pod"], sortColumn: "age", sortDesc: true, healthFilter: "restarted",
		gitOpsFilter: "", contextFilter: ["prod", "gone"], selectedNamespaces: ["payments"] } satisfies Partial<PathStateResourceBrowserState>;
	const saved = { ...view, contexts: ["prod", "gone"] };
	const source = { browser: own, contexts: ["prod", "staging"], namespaceLimits: [], customResourcesEnabled: true, sortLost: false };
	expect(viewChanged(saved, source)).toBe(false);
	for (const edit of [
		{ search: "" }, { selectedKinds: ["Pod" as const] }, { sortDesc: false }, { healthFilter: "all" as const }, { gitOpsFilter: "app" },
		{ contextFilter: [] }, { selectedNamespaces: [] },
	]) expect(viewChanged(saved, { ...source, browser: { ...own, ...edit } })).toBe(true);
	// The notices name these, so they are not the user's edits.
	expect(viewChanged(saved, { ...source, customResourcesEnabled: false, browser: { ...own, selectedKinds: ["Pod", "Node"] } })).toBe(false);
	expect(viewChanged({ ...saved, allNamespaces: true, namespaces: [] }, { ...source, namespaceLimits: ["operations"], browser: { ...own, selectedNamespaces: [] } })).toBe(false);
	const byColumn = { ...saved, sort: { column: "printer:integer:Replicas" as const, desc: true } };
	const byName = { ...own, sortColumn: "name" as const, sortDesc: false };
	expect(viewChanged(byColumn, { ...source, browser: byName, sortLost: true })).toBe(false);
	expect(viewChanged(byColumn, { ...source, browser: byName })).toBe(true);
	expect(viewChanged(byColumn, { ...source, browser: { ...byName, sortColumn: "kind" }, sortLost: true })).toBe(true);
});

test("the palette puts a view's exact name above every other result", () => {
	const views = [{ ...view, id: "old", name: "Old payments" }, { ...view, id: "own", name: "Payments" }];
	const titles = (query: string) => namedViewResults(views, query, () => {}).map(({ title }) => title);
	expect(titles(" payments ")).toEqual(["Payments", "Old payments"]);
	expect(titles("payment")).toEqual(["Old payments", "Payments"]);
	expect(namesView(views, " PAYMENTS ")).toBe(true);
	expect(namesView(views, "payment")).toBe(false);
	expect(namesView(views, "")).toBe(false);
	const groups = (["Resources", "Actions", "Views"] as const).map((category) => ({ category }));
	expect(viewsFirst(groups).map(({ category }) => category)).toEqual(["Views", "Resources", "Actions"]);
});

test("a reload keeps an opened view's scope, and leaving the view drops it", () => {
	const workspace = createWorkspaceRecord({ name: "Prod", clusterContext: "prod", namespaces: ["default"] });
	const opened = navigateWorkspace(createWorkspaceNavigation(workspace), { type: "openNamedView", view });
	const shown = navigateWorkspace(opened, { type: "updateResourceBrowserPath", pathState: browser });
	const snapshot = sanitizePathStateSnapshot({
		version: 1, runtime: "svelte", launcherView: "workspaces",
		workspace: workspaceNavigationSnapshot(shown, { workspaceId: workspace.id, expandedSections: [], detail: null, surfaces: null }),
	});
	const restored = createWorkspaceNavigation(workspace, snapshot?.workspace);
	expect(restored.namedView?.view).toEqual(view);
	expect(restored.resourceNamespaceOverride).toEqual(["payments"]);
	expect(restored.resourceBrowserPathState).toEqual(browser);
	const settings = navigateWorkspace(shown, { type: "openSettings" });
	expect(settings.namedView).toBeNull();
	expect(navigateWorkspace(settings, { type: "closeSettings" }).namedView).toEqual(shown.namedView);
	expect(navigateWorkspace(shown, { type: "openResources" }).namedView).toBeNull();
});

test("renaming an opened view changes only its name, and a deleted view is not another entry with its ID", () => {
	const workspace = createWorkspaceRecord({ name: "Prod", clusterContext: "prod", namespaces: ["default"] });
	const opened = navigateWorkspace(createWorkspaceNavigation(workspace), { type: "openNamedView", view });
	const shown = navigateWorkspace(opened, { type: "updateResourceBrowserPath", pathState: browser });
	const renamed = navigateWorkspace(shown, { type: "namedViewStored", id: "one", name: "Crash loops" });
	expect(renamed).toEqual({ ...shown, namedView: { view: { ...view, name: "Crash loops" }, revision: 1 } });
	expect(navigateWorkspace(shown, { type: "namedViewStored", id: "two", name: "Other" })).toEqual(shown);
	const settings = navigateWorkspace(navigateWorkspace(shown, { type: "openSettings" }), { type: "namedViewStored", id: "one", name: "Crash loops" });
	expect(navigateWorkspace(settings, { type: "closeSettings" }).namedView).toEqual(renamed.namedView);
	const deleted = navigateWorkspace(renamed, { type: "namedViewStored", id: "one", name: null });
	expect(navigateWorkspace(deleted, { type: "namedViewStored", id: "one", name: "Twin" }).namedView?.view.name).toBe("Crash loops");
});

test("the stored workspace keeps its views, and a failed write changes nothing", () => {
	const values = new Map<string, string>();
	let full = false;
	const storage = {
		getItem: (key: string) => values.get(key) ?? null,
		setItem: (key: string, value: string) => { if (full) throw new Error("quota"); values.set(key, value); },
	};
	const store = createWorkspaceStore(storage);
	const { id } = store.createWorkspace({ name: "Prod", clusterContext: "prod", namespaces: [] });
	store.updateNamedViews(id, (stored) => [...addNamedView(stored, view), future]);
	store.updateWorkspace(id, { name: "Production", clusterContext: "prod", namespaces: ["default"] });
	const read = () => {
		let views: unknown;
		createWorkspaceStore(storage).workspaces.subscribe(([workspace]) => { views = workspace?.namedViews; })();
		return views;
	};
	expect(read()).toEqual([...addNamedView([], view), future]);
	full = true;
	expect(() => store.updateNamedViews(id, () => [])).toThrow("quota");
	store.workspaces.subscribe(([workspace]) => expect(workspace?.namedViews).toHaveLength(2))();
});
