import { createWorkspaceRecord } from "@/lib/workspace-model";
import type { ArgoApplicationSummary } from "@/lib/gitops-types";
import type { PathStateResourceBrowserState } from "@/lib/path-state";
import type { ResourceSummary } from "@/lib/types";
import {
	buildWorkspaceNavigationModel,
	createWorkspaceNavigation,
	navigateWorkspace,
	workspaceNavigationSnapshot,
} from "./workspaceNavigation";

declare function describe(name: string, fn: () => void): void;
declare function test(name: string, fn: () => void): void;
declare function expect<T>(actual: T): {
	toBe<Expected>(expected: Expected): void;
	toEqual<Expected>(expected: Expected): void;
	toMatchObject<Expected>(expected: Expected): void;
};

const workspace = createWorkspaceRecord({
	name: "Ops",
	clusterContext: "kind-dev",
	namespaces: ["payments"],
});

const resource: ResourceSummary = {
	cluster: "kind-dev",
	kind: "Deployment",
	name: "checkout",
	namespace: "payments",
	age: "1d",
	health: "healthy",
};

const argoApplication: ArgoApplicationSummary = {
	cluster: "kind-dev",
	name: "checkout",
	age: "1d",
	namespace: "argocd",
	project: null,
	syncStatus: null,
	healthStatus: null,
	destinationNamespace: null,
	destinationServer: null,
	sourceRepo: null,
	sourceRevision: null,
	resourceNamespaces: [],
};

describe("workspace navigation", () => {
	test("restores only a matching workspace path", () => {
		const matching = createWorkspaceNavigation(workspace, {
			workspaceId: workspace.id,
			viewMode: "argo",
			selectedNode: null,
			expandedSections: ["section:argo"],
			resourceInitialSearch: "checkout",
			resourceInitialGitOpsFilter: "",
			resourceInitialHealthFilter: "all",
			resourceNamespaceOverride: null,
			focusedResource: null,
			restoreTargetResource: null,
			targetHelmRelease: null,
			targetGitOpsApplication: { name: "checkout", namespace: "argocd", cluster: "kind-dev" },
			resources: null,
			detail: null,
			surfaces: null,
		});
		const different = createWorkspaceNavigation(workspace, {
			...workspaceNavigationSnapshot(matching, {
				workspaceId: "different-workspace",
				expandedSections: [],
				detail: null,
				surfaces: null,
			}),
		});

		expect(matching.viewMode).toBe("argo");
		expect(matching.selectedNode).toBe(null);
		expect(matching.targetGitOpsApplication).toEqual({ name: "checkout", namespace: "argocd", cluster: "kind-dev" });
		expect(different.viewMode).toBe("overview");
		expect(different.selectedNode).toEqual({
			type: "section",
			section: "workspaceOverview",
		});
	});

	test("opens resource handoffs and resets stale surface targets", () => {
		const argo = navigateWorkspace(createWorkspaceNavigation(workspace), {
			type: "openArgo",
			application: { name: "old-app" },
		});
		const resources = navigateWorkspace(argo, {
			type: "openResources",
			namespaces: ["payments", "billing"],
			search: "checkout",
			gitOpsFilter: "checkout",
			healthFilter: "degraded",
			gitOpsFocusApplication: argoApplication,
		});

		expect(resources).toMatchObject({
			viewMode: "resources",
			selectedNode: null,
			targetGitOpsApplication: null,
			targetHelmRelease: null,
			focusedResource: null,
			resourceInitialSearch: "checkout",
			resourceInitialGitOpsFilter: "checkout",
			resourceInitialHealthFilter: "degraded",
			resourceNamespaceOverride: ["payments", "billing"],
			resourceGitOpsFocusApplication: argoApplication,
		});
	});

	test("routes tree and resource selections while clearing handoff state", () => {
		const initial = navigateWorkspace(createWorkspaceNavigation(workspace), {
			type: "openResources",
			search: "stale",
			gitOpsFilter: "stale",
			healthFilter: "attention",
			gitOpsFocusApplication: argoApplication,
		});
		const incidents = navigateWorkspace(initial, {
			type: "selectNode",
			node: { type: "section", section: "incidents" },
		});
		const selected = navigateWorkspace(incidents, {
			type: "selectResource",
			resource,
			node: {
				type: "kind",
				section: "workloads",
				kind: "Deployment",
				namespace: "payments",
			},
		});

		expect(incidents).toMatchObject({
			viewMode: "incidents",
			initialIncidentFilter: "all",
			resourceInitialSearch: "",
			resourceInitialGitOpsFilter: "",
			resourceInitialHealthFilter: "all",
			resourceNamespaceOverride: null,
			resourceGitOpsFocusApplication: null,
		});
		expect(selected.viewMode).toBe("resources");
		expect(selected.focusedResource).toEqual(resource);
	});

	test("routes settings, Helm, GitOps, and live-session surfaces", () => {
		const initial = createWorkspaceNavigation(workspace);
		const settings = navigateWorkspace(initial, { type: "openSettings" });
		const overview = navigateWorkspace(settings, { type: "closeSettings" });
		const helm = navigateWorkspace(overview, {
			type: "openHelmRelease",
			name: "checkout",
			namespace: "payments",
			cluster: "kind-staging",
		});
		const argo = navigateWorkspace(helm, {
			type: "openArgo",
			application: { name: "checkout" },
		});
		const portForwards = navigateWorkspace(argo, { type: "openPortForwards" });

		expect(settings).toMatchObject({ viewMode: "settings", selectedNode: null });
		expect(overview).toMatchObject({
			viewMode: "overview",
			selectedNode: { type: "section", section: "workspaceOverview" },
		});
		expect(helm).toMatchObject({
			viewMode: "helm",
			targetHelmRelease: { name: "checkout", namespace: "payments", cluster: "kind-staging" },
			helmContext: "kind-staging",
		});
		const settingsFromHelm = navigateWorkspace(helm, { type: "openSettings" });
		const backToHelm = navigateWorkspace(settingsFromHelm, { type: "closeSettings" });
		expect(backToHelm).toMatchObject({
			viewMode: "helm",
			selectedNode: { type: "section", section: "helm" },
			helmContext: "kind-staging",
			targetHelmRelease: { name: "checkout", namespace: "payments", cluster: "kind-staging" },
		});
		const allResources = navigateWorkspace(overview, {
			type: "openResources",
			namespaces: ["payments", "shop"],
		});
		const settingsFromResources = navigateWorkspace(allResources, { type: "openSettings" });
		const backToResources = navigateWorkspace(settingsFromResources, { type: "closeSettings" });
		expect(backToResources).toMatchObject({
			viewMode: "resources",
			selectedNode: null,
			resourceNamespaceOverride: ["payments", "shop"],
		});
		expect(argo).toMatchObject({
			viewMode: "argo",
			targetHelmRelease: null,
			helmContext: null,
			targetGitOpsApplication: { name: "checkout" },
		});
		expect(portForwards).toMatchObject({
			viewMode: "portForwards",
			targetGitOpsApplication: null,
			selectedNode: { type: "section", section: "portForwards" },
		});
	});

	test("derives query-safe models for workspace surfaces", () => {
		const surfaces = [
			{ type: "openSettings" as const },
			{ type: "openArgo" as const },
			{ type: "openHelmRelease" as const, name: "checkout", cluster: "kind-dev" },
			{ type: "openIncidents" as const },
			{ type: "openPortForwards" as const },
		];
		for (const intent of surfaces) {
			const navigation = navigateWorkspace(
				createWorkspaceNavigation(workspace),
				intent,
			);
			expect(
				buildWorkspaceNavigationModel(workspace, navigation).resourceBrowserScope
					.canQuery,
			).toBe(false);
		}

		const overview = buildWorkspaceNavigationModel(
			workspace,
			createWorkspaceNavigation(workspace),
		);
		expect(overview.activeSurface).toBe("overview");
		expect(overview.title).toBe("Ops");
		expect(overview.resourceBrowserScope.canQuery).toBe(false);

		const namespaceList = buildWorkspaceNavigationModel(workspace, {
			...createWorkspaceNavigation(workspace),
			viewMode: "resources",
			selectedNode: { type: "section", section: "namespaces" },
		});
		expect(namespaceList.isNamespaceList).toBe(true);
		expect(namespaceList.resourceBrowserScope.canQuery).toBe(false);
	});

	test("applies explicit namespace overrides inside the navigation model", () => {
		const navigation = navigateWorkspace(createWorkspaceNavigation(workspace), {
			type: "openResources",
			namespaces: ["payments", "billing"],
		});
		const model = buildWorkspaceNavigationModel(workspace, navigation);

		expect(model.activeSurface).toBe("resources");
		expect(model.resourceBrowserScope.canQuery).toBe(true);
		expect(model.resourceBrowserScope.namespaces).toEqual([
			"payments",
			"billing",
		]);
	});

	test("keeps namespace and kind scopes paired for a namespace leaf", () => {
		const navigation = navigateWorkspace(createWorkspaceNavigation(workspace), {
			type: "selectNode",
			node: {
				type: "kind",
				section: "namespaces",
				namespace: "payments",
				group: "Workloads",
				kind: "Pod",
			},
		});
		const scope = buildWorkspaceNavigationModel(
			workspace,
			navigation,
		).resourceBrowserScope;

		expect(scope.namespaces).toEqual(["payments"]);
		expect(scope.kinds).toEqual(["Pod"]);
	});

	test("preserves stale serialized state for a matching workspace", () => {
		const restored = createWorkspaceNavigation(workspace, {
			workspaceId: workspace.id,
			viewMode: "resources",
			selectedNode: {
				type: "kind",
				section: "workloads",
				kind: "Deployment",
				namespace: "removed-namespace",
			},
			expandedSections: [],
			resourceInitialSearch: "",
			resourceInitialGitOpsFilter: "",
			resourceInitialHealthFilter: "all",
			resourceNamespaceOverride: null,
			focusedResource: null,
			restoreTargetResource: null,
			targetHelmRelease: null,
			targetGitOpsApplication: null,
			resources: null,
			detail: null,
			surfaces: null,
		});

		expect(restored.selectedNode).toMatchObject({
			namespace: "removed-namespace",
		});
		expect(
			buildWorkspaceNavigationModel(workspace, restored).resourceBrowserScope
				.namespaces,
		).toEqual(["removed-namespace"]);
	});

	test("encodes focused resource as the restore target", () => {
		const focused = navigateWorkspace(createWorkspaceNavigation(workspace), {
			type: "focusResource",
			resource,
		});
		const snapshot = workspaceNavigationSnapshot(focused, {
			workspaceId: workspace.id,
			expandedSections: ["section:workloads"],
			detail: null,
			surfaces: null,
		});

		expect(snapshot.focusedResource).toMatchObject({
			kind: "Deployment",
			name: "checkout",
		});
		expect(snapshot.restoreTargetResource).toEqual(snapshot.focusedResource);
	});

	test("ignores an unchanged resource-browser path state", () => {
		const pathState: PathStateResourceBrowserState = {
			selectedNamespaces: ["payments"],
			selectedKinds: ["Deployment"],
			search: "",
			gitOpsFilter: "",
			healthFilter: "all",
			sortColumn: "name",
			sortDesc: false,
			pageIndex: 0,
			scopeEditorOpen: false,
			collapsedGroups: [],
			topologyMode: "ownership",
			selectedTopologyNodeId: null,
			mapPanelOpen: true,
			tablePanelOpen: true,
		};
		const initial = navigateWorkspace(createWorkspaceNavigation(workspace), {
			type: "updateResourceBrowserPath",
			pathState,
		});
		const unchanged = navigateWorkspace(initial, {
			type: "updateResourceBrowserPath",
			pathState: { ...pathState },
		});

		expect(unchanged).toBe(initial);
	});

	test("clears cluster-bound navigation after a context change", () => {
		const focused = navigateWorkspace(createWorkspaceNavigation(workspace), {
			type: "selectResource",
			resource,
			node: { type: "kind", section: "workloads", kind: "Deployment" },
		});
		const changed = navigateWorkspace(focused, { type: "changeCluster" });

		expect(changed).toMatchObject({
			viewMode: "resources",
			selectedNode: null,
			focusedResource: null,
			restoreTargetResource: null,
			targetHelmRelease: null,
			targetGitOpsApplication: null,
			resourceGitOpsFocusApplication: null,
			stickyKinds: null,
		});
	});

	test("preserves sticky kinds across view and namespace navigation and clears on cluster change", () => {
		const initial = createWorkspaceNavigation(workspace);
		const narrowed = navigateWorkspace(initial, {
			type: "setStickyKinds",
			kinds: ["Deployment"],
		});
		const afterHelm = navigateWorkspace(narrowed, {
			type: "openHelmRelease",
			name: "payments",
			namespace: "payments",
			cluster: "prod",
		});
		const backToResources = navigateWorkspace(afterHelm, {
			type: "openResources",
			namespaces: "payments",
		});
		const model = buildWorkspaceNavigationModel(workspace, backToResources, []);
		expect(model.resourceBrowserScope.kinds).toEqual(["Deployment"]);
		expect(model.resourceBrowserScope.hasStickyKinds).toBe(true);

		const afterClusterChange = navigateWorkspace(backToResources, { type: "changeCluster" });
		const resetModel = buildWorkspaceNavigationModel(workspace, afterClusterChange, []);
		expect(resetModel.resourceBrowserScope.kinds).toEqual(workspace.scope.kinds);
		expect(resetModel.resourceBrowserScope.hasStickyKinds).toBe(false);
	});
});
