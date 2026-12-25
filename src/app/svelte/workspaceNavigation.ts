import {
	ARGO_PROVIDER_GROUP_ID,
	FLUX_FAMILIES,
	FLUX_PROVIDER_GROUP_ID,
} from "@/features/gitops/gitops-nav";
import { INSTALL_CHART_LABEL } from "@/features/helm/helm-nav";
import type { KindPickerSelection } from "@/features/resources/resourceBrowserModel";
import type { ArgoApplicationSummary } from "@/lib/gitops-types";
import { kindLabel } from "@/lib/kind-identity";
import type { NamedView } from "@/lib/named-views";
import {
	type PathStateHealthFilter,
	type PathStateIncidentFilter,
	type PathStateResourceBrowserState,
	type PathStateResourceDetailState,
	type PathStateSurfacesState,
	type PathStateTargetRef,
	type PathStateWorkspaceSnapshot,
	type PathStateWorkspaceViewMode,
	resourceRefFromSummary,
	resourceSummaryFromRef,
} from "@/lib/path-state";
import {
	isSectionName,
	resolveTreeScope,
	SECTIONS,
	type SectionName,
	type TreeNodeId,
} from "@/lib/tree-nav";
import type { DiscoveredResourceKind, ResourceKindSelection, ResourceSummary } from "@/lib/types";
import type { SavedWorkspace } from "@/lib/workspace-model";

export interface ResourceBrowserScope {
	canQuery: boolean;
	namespaces: string[];
	kinds: ResourceKindSelection[];
	/** The kinds are a sidebar category's, so kinds discovered later, such as custom kinds, stay unselected. */
	categoryKinds: boolean;
}

export interface WorkspaceNavigationModel {
	activeSurface: WorkspaceViewMode;
	title: string;
	placeholder: string;
	isOverview: boolean;
	isNamespaceList: boolean;
	resourceBrowserScope: ResourceBrowserScope;
}

const SECTION_LABELS = new Map<string, string>([
	["workspaceOverview", "Workspace Overview"],
	["fleet", "Fleet"],
	["clusterOverview", "Cluster Overview"],
	["namespaces", "Namespaces"],
	["workloads", "Workloads"],
	["network", "Network"],
	["config", "Config"],
	["storage", "Storage"],
	["discovered", "Custom Resources"],
	["argo", "GitOps"],
	["helm", "Helm"],
	["manifests", "Manifests"],
	["incidents", "Incidents"],
	["portForwards", "Port Forwards"],
	["rbac", "RBAC"],
]);

function gitOpsGroupLabel(group: string | undefined): string | null {
	if (group === ARGO_PROVIDER_GROUP_ID) return "Argo CD";
	if (group === FLUX_PROVIDER_GROUP_ID) return "Flux";
	return FLUX_FAMILIES.find((family) => family.groupId === group)?.label ?? null;
}

type NavigationScopeState = Pick<WorkspaceNavigationState, "viewMode" | "selectedNode" | "resourceNamespaceOverride">;
type NavigationWorkspace = Pick<SavedWorkspace, "name" | "scope">;

function isNamespaceListView(state: NavigationScopeState): boolean {
	return (
		state.viewMode === "resources" &&
		state.selectedNode?.type === "section" &&
		state.selectedNode.section === "namespaces"
	);
}

function resourceBrowserScope(
	workspace: NavigationWorkspace,
	state: NavigationScopeState,
	customResourceKinds: DiscoveredResourceKind[],
): ResourceBrowserScope {
	if (state.viewMode !== "resources" || isNamespaceListView(state)) {
		return { canQuery: false, namespaces: [], kinds: [], categoryKinds: false };
	}
	const scope = resolveTreeScope(state.selectedNode);
	if (
		scope.argoMode ||
		scope.helmMode ||
		scope.incidentMode ||
		scope.portForwardMode ||
		scope.rbacMode
	) {
		return { canQuery: false, namespaces: [], kinds: [], categoryKinds: false };
	}
	// The "All namespaces" Custom Resources section selects the custom kinds present in the workspace.
	const customSection = state.selectedNode?.type === "section" && scope.section === "discovered";
	const kinds = customSection
		? [...customResourceKinds]
		: scope.kinds.length > 0
			? scope.kinds
			: [...workspace.scope.kinds];
	const namespaces = state.resourceNamespaceOverride ??
		(scope.namespace
			? [scope.namespace]
			: scope.section === "namespaces" || scope.clusterScoped
				? []
				: [...workspace.scope.namespaces]);
	return {
		canQuery: kinds.length > 0,
		namespaces,
		kinds,
		categoryKinds: customSection || (state.selectedNode?.type !== "kind" && scope.group !== null),
	};
}

function workspaceTitle(
	workspace: NavigationWorkspace,
	state: NavigationScopeState,
): string {
	const scope = resolveTreeScope(state.selectedNode);
	if (state.viewMode === "overview") return workspace.name;
	if (state.viewMode === "settings") return "Settings";
	if (state.viewMode === "fleet") return "Fleet";
	if (state.viewMode === "manifests") return "Manifests";
	if (state.viewMode === "helm") return state.selectedNode?.kind === INSTALL_CHART_LABEL ? INSTALL_CHART_LABEL : "Helm Releases";
	if (state.viewMode === "incidents") return "Incident Cockpit";
	if (state.viewMode === "portForwards") return "Port Forwards";
	if (state.viewMode === "rbac") {
		return state.selectedNode?.type === "kind" && state.selectedNode.kind
			? state.selectedNode.kind
			: "RBAC";
	}
	if (state.viewMode === "argo") {
		if (state.selectedNode?.type === "group") {
			return gitOpsGroupLabel(state.selectedNode.group) ?? "GitOps";
		}
		return state.selectedNode?.type === "kind" && state.selectedNode.kind
			? state.selectedNode.kind
			: "GitOps";
	}
	if (!scope.section) return "Kubernetes Resources";
	if (scope.section === "clusterOverview") {
		return scope.kinds.length === 1
			? `${kindLabel(scope.kinds[0])} Resources`
			: "Cluster Overview";
	}
	if (scope.section === "namespaces" && scope.namespace) {
		return scope.group ? `${scope.namespace} / ${scope.group}` : scope.namespace;
	}
	if (scope.group) return scope.group;
	if (scope.kinds.length === 1) {
		return `${kindLabel(scope.kinds[0])} Resources`;
	}
	return SECTION_LABELS.get(scope.section) ?? scope.section;
}

function workspacePlaceholder(state: NavigationScopeState): string {
	if (state.viewMode === "overview") {
		return "Use the sidebar to open resource and app surfaces for this workspace.";
	}
	if (state.viewMode === "settings") {
		return "Adjust runtime, safety, and workspace preferences.";
	}
	const scope = resolveTreeScope(state.selectedNode);
	if (scope.kinds.length > 0) return "Browse live resources for this scope.";
	if (scope.argoMode) return "Inspect GitOps applications and sources.";
	if (scope.helmMode) return "Inspect Helm releases, values, and manifests.";
	if (scope.incidentMode) return "Review incident signals and timelines.";
	if (scope.portForwardMode) return "Review saved and active live sessions.";
	if (scope.rbacMode) return "Inspect RBAC bindings, subjects, and permissions.";
	return "Select a sidebar item to open a workspace surface.";
}

export function buildWorkspaceNavigationModel(
	workspace: NavigationWorkspace,
	state: NavigationScopeState,
	customResourceKinds: DiscoveredResourceKind[] = [],
): WorkspaceNavigationModel {
	return {
		activeSurface: state.viewMode,
		title: workspaceTitle(workspace, state),
		placeholder: workspacePlaceholder(state),
		isOverview: state.viewMode === "overview",
		isNamespaceList: isNamespaceListView(state),
		resourceBrowserScope: resourceBrowserScope(workspace, state, customResourceKinds),
	};
}

export type WorkspaceViewMode = PathStateWorkspaceViewMode;

export const DEFAULT_WORKSPACE_VIEW: WorkspaceViewMode = "overview";
export const DEFAULT_WORKSPACE_NODE: TreeNodeId = {
	type: "section",
	section: "workspaceOverview",
};

/** An opened named view. Each opening has its own revision, so reopening applies it again. */
export interface OpenedNamedView {
	view: NamedView;
	revision: number;
	/** The view was deleted. Another stored entry with its ID is not this view. */
	deleted?: boolean;
}

export interface WorkspaceNavigationState {
	selectedNode: TreeNodeId | null;
	viewMode: WorkspaceViewMode;
	focusedResource: ResourceSummary | null;
	restoreTargetResource: ResourceSummary | null;
	targetHelmRelease: PathStateTargetRef | null;
	/**
	 * The context the Helm page reads, set when a release opens from a resource
	 * in another workspace context. `null` reads the workspace's primary context.
	 */
	helmContext: string | null;
	targetGitOpsApplication: PathStateTargetRef | null;
	resourceGitOpsFocusApplication: ArgoApplicationSummary | null;
	resourceInitialSearch: string;
	resourceInitialGitOpsFilter: string;
	resourceInitialHealthFilter: PathStateHealthFilter;
	resourceNamespaceOverride: string[] | null;
	/** The named view the resource browser shows, until the user goes somewhere else. */
	namedView: OpenedNamedView | null;
	resourceBrowserPathState: PathStateResourceBrowserState | null;
	initialIncidentFilter: PathStateIncidentFilter;
	/** The route open immediately before entering Settings, restored by Back to app. */
	returnFromSettings: {
		selectedNode: TreeNodeId | null;
		viewMode: WorkspaceViewMode;
		resourceNamespaceOverride: string[] | null;
		namedView: OpenedNamedView | null;
		helmContext: string | null;
		targetHelmRelease: PathStateTargetRef | null;
		targetGitOpsApplication: PathStateTargetRef | null;
		resourceGitOpsFocusApplication: ArgoApplicationSummary | null;
	} | null;
}

export type WorkspaceNavigationIntent =
	| { type: "openLauncher" }
	| { type: "changeCluster" }
	| { type: "openSettings" }
	| { type: "closeSettings" }
	| { type: "returnFromRbac"; target: WorkspaceNavigationState }
	| {
			type: "openResources";
			namespaces?: string | string[];
			search?: string;
			gitOpsFilter?: string;
			healthFilter?: PathStateHealthFilter;
			gitOpsFocusApplication?: ArgoApplicationSummary | null;
	  }
	| { type: "openNamedView"; view: NamedView }
	/** A stored view got a new name, or was deleted when `name` is null. */
	| { type: "namedViewStored"; id: string; name: string | null }
	| { type: "openHelmRelease"; name: string; namespace?: string | null; cluster: string }
	| { type: "openArgo"; application?: PathStateTargetRef }
	| { type: "openIncidents"; filter?: PathStateIncidentFilter }
	| { type: "openPortForwards" }
	| { type: "selectNode"; node: TreeNodeId }
	| { type: "selectResource"; resource: ResourceSummary; node: TreeNodeId }
	| { type: "focusResource"; resource: ResourceSummary }
	| { type: "inspectResource"; resource: ResourceSummary }
	| { type: "updateResourceBrowserPath"; pathState: PathStateResourceBrowserState | null }
	| { type: "clearResource" }
	| { type: "clearHelmTarget" }
	| { type: "clearGitOpsTarget" };

export function createWorkspaceNavigation(
	workspace: SavedWorkspace,
	snapshot: PathStateWorkspaceSnapshot | null = null,
): WorkspaceNavigationState {
	const restored = workspacePathForWorkspace(workspace, snapshot);
	const restoreRef = restored?.restoreTargetResource ?? restored?.focusedResource ?? null;
	const targetHelmRelease =
		restored?.targetHelmRelease ?? restored?.surfaces?.selectedHelmRelease ?? null;
	return {
		selectedNode: restored ? restored.selectedNode : DEFAULT_WORKSPACE_NODE,
		viewMode: restored?.viewMode ?? DEFAULT_WORKSPACE_VIEW,
		focusedResource: null,
		restoreTargetResource: restoreRef ? resourceSummaryFromRef(restoreRef) : null,
		targetHelmRelease,
		helmContext: targetHelmRelease?.cluster ?? null,
		targetGitOpsApplication:
			restored?.targetGitOpsApplication ??
			restored?.surfaces?.selectedGitOpsApplication ??
			null,
		resourceGitOpsFocusApplication: null,
		resourceInitialSearch: restored?.resourceInitialSearch ?? "",
		resourceInitialGitOpsFilter: restored?.resourceInitialGitOpsFilter ?? "",
		resourceInitialHealthFilter: restored?.resourceInitialHealthFilter ?? "all",
		resourceNamespaceOverride: restored?.resourceNamespaceOverride ?? null,
		namedView: restored?.namedView ? { view: restored.namedView, revision: 0 } : null,
		resourceBrowserPathState: restored?.resources ?? null,
		initialIncidentFilter: restored?.surfaces?.incidentFilter ?? "all",
		returnFromSettings: null,
	};
	}
export function workspacePathForWorkspace(
	workspace: SavedWorkspace,
	snapshot: PathStateWorkspaceSnapshot | null,
): PathStateWorkspaceSnapshot | null {
	return snapshot?.workspaceId === workspace.id ? snapshot : null;
}

/** The picker is session-only and independent of the current route's serialized browser state. */
interface WorkspaceSession {
	context: string;
	path: PathStateWorkspaceSnapshot;
	kindSelection: KindPickerSelection | null;
}

const sessionWorkspacePaths = new Map<string, WorkspaceSession>();

export function rememberWorkspacePath(session: WorkspaceSession): void {
	sessionWorkspacePaths.set(session.path.workspaceId, session);
}

export function rememberedWorkspacePath(workspace: SavedWorkspace): WorkspaceSession | null {
	const session = sessionWorkspacePaths.get(workspace.id);
	return session && session.context === workspace.scope.clusterContext ? session : null;
}

function clearHandoffs(state: WorkspaceNavigationState): WorkspaceNavigationState {
	return {
		...state,
		targetHelmRelease: null,
		helmContext: null,
		targetGitOpsApplication: null,
		restoreTargetResource: null,
		focusedResource: null,
		resourceInitialSearch: "",
		resourceInitialGitOpsFilter: "",
		resourceInitialHealthFilter: "all",
		resourceNamespaceOverride: null,
		namedView: null,
		returnFromSettings: null,
	};
}

function storedNamedView(opened: OpenedNamedView | null, { id, name }: { id: string; name: string | null }): OpenedNamedView | null {
	if (!opened || opened.deleted || opened.view.id !== id) return opened;
	return name === null ? { ...opened, deleted: true } : { ...opened, view: { ...opened.view, name } };
}

export function navigateWorkspace(
	state: WorkspaceNavigationState,
	intent: WorkspaceNavigationIntent,
): WorkspaceNavigationState {
	if (intent.type === "returnFromRbac") return intent.target;
	if (intent.type === "namedViewStored") {
		const { returnFromSettings } = state;
		return {
			...state,
			namedView: storedNamedView(state.namedView, intent),
			returnFromSettings: returnFromSettings && { ...returnFromSettings, namedView: storedNamedView(returnFromSettings.namedView, intent) },
		};
	}
	if (intent.type === "clearHelmTarget") return { ...state, targetHelmRelease: null };
	if (intent.type === "clearGitOpsTarget") {
		return { ...state, targetGitOpsApplication: null };
	}
	if (intent.type === "focusResource") {
		return { ...state, focusedResource: intent.resource, restoreTargetResource: null };
	}
	if (intent.type === "updateResourceBrowserPath") {
		if (JSON.stringify(state.resourceBrowserPathState) === JSON.stringify(intent.pathState)) {
			return state;
		}
		return { ...state, resourceBrowserPathState: intent.pathState };
	}
	if (intent.type === "inspectResource") {
		return {
			...state,
			targetHelmRelease: null,
			targetGitOpsApplication: null,
			restoreTargetResource: null,
			focusedResource: intent.resource,
		};
	}
	if (intent.type === "clearResource") {
		return { ...state, focusedResource: null, restoreTargetResource: null };
	}
	if (intent.type === "closeSettings") {
		const target = state.returnFromSettings;
		if (!target) {
			return {
				...state,
				selectedNode: DEFAULT_WORKSPACE_NODE,
				viewMode: "overview",
				returnFromSettings: null,
			};
		}
		return {
			...state,
			selectedNode: target.selectedNode,
			viewMode: target.viewMode,
			resourceNamespaceOverride: target.resourceNamespaceOverride,
			namedView: target.namedView,
			helmContext: target.helmContext,
			targetHelmRelease: target.targetHelmRelease,
			targetGitOpsApplication: target.targetGitOpsApplication,
			resourceGitOpsFocusApplication: target.resourceGitOpsFocusApplication,
			returnFromSettings: null,
		};
	}

	const cleared = clearHandoffs(state);
	if (intent.type === "openLauncher") return cleared;
	if (intent.type === "changeCluster") {
		return {
			...cleared,
			resourceBrowserPathState: null,
			resourceGitOpsFocusApplication: null,
			selectedNode: null,
			viewMode: "resources",
		};
	}
	if (intent.type === "openSettings") {
		const returnFromSettings =
			state.viewMode === "settings"
				? state.returnFromSettings
				: {
						selectedNode: state.selectedNode,
						viewMode: state.viewMode,
						resourceNamespaceOverride: state.resourceNamespaceOverride,
						namedView: state.namedView,
						helmContext: state.helmContext,
						targetHelmRelease: state.targetHelmRelease,
						targetGitOpsApplication: state.targetGitOpsApplication,
						resourceGitOpsFocusApplication: state.resourceGitOpsFocusApplication,
					};
		return { ...cleared, selectedNode: null, viewMode: "settings", returnFromSettings };
	}
	if (intent.type === "openResources") {
		const namespaces = intent.namespaces;
		return {
			...cleared,
			resourceGitOpsFocusApplication: intent.gitOpsFocusApplication ?? null,
			resourceInitialSearch: intent.search ?? "",
			resourceInitialGitOpsFilter: intent.gitOpsFilter ?? "",
			resourceInitialHealthFilter: intent.healthFilter ?? "all",
			resourceBrowserPathState: null,
			resourceNamespaceOverride: Array.isArray(namespaces) ? namespaces : null,
			selectedNode:
				namespaces !== undefined && !Array.isArray(namespaces)
					? { type: "namespace", section: "namespaces", namespace: namespaces }
					: null,
			viewMode: "resources",
		};
	}
	if (intent.type === "openNamedView") {
		return {
			...cleared,
			resourceGitOpsFocusApplication: null,
			resourceBrowserPathState: null,
			// The view's own scope. An opened view reads only the part inside the workspace's namespaces
			// (`namespacesInWorkspace`), which can change while this state is kept.
			resourceNamespaceOverride: intent.view.allNamespaces ? [] : intent.view.namespaces,
			namedView: { view: intent.view, revision: (state.namedView?.revision ?? 0) + 1 },
			selectedNode: null,
			viewMode: "resources",
		};
	}
	if (intent.type === "openHelmRelease") {
		return {
			...cleared,
			targetHelmRelease: { name: intent.name, namespace: intent.namespace, cluster: intent.cluster },
			helmContext: intent.cluster,
			selectedNode: { type: "section", section: "helm" },
			viewMode: "helm",
		};
	}
	if (intent.type === "openArgo") {
		return {
			...cleared,
			targetGitOpsApplication: intent.application ?? null,
			selectedNode: { type: "section", section: "argo" },
			viewMode: "argo",
		};
	}
	if (intent.type === "openIncidents") {
		return {
			...cleared,
			initialIncidentFilter: intent.filter ?? "all",
			selectedNode: { type: "section", section: "incidents" },
			viewMode: "incidents",
		};
	}
	if (intent.type === "openPortForwards") {
		return {
			...cleared,
			selectedNode: { type: "section", section: "portForwards" },
			viewMode: "portForwards",
		};
	}
	if (intent.type === "selectNode") {
		return {
			...cleared,
			resourceBrowserPathState: null,
			resourceGitOpsFocusApplication: null,
			initialIncidentFilter:
				intent.node.type === "section" && intent.node.section === "incidents"
					? "all"
					: state.initialIncidentFilter,
			selectedNode: intent.node,
			viewMode: viewModeForTreeNode(intent.node),
		};
	}
	return {
		...cleared,
		resourceGitOpsFocusApplication: null,
		focusedResource: intent.resource,
		selectedNode: intent.node,
		viewMode: "resources",
	};
}

export function workspaceNavigationSnapshot(
	state: WorkspaceNavigationState,
	path: {
		workspaceId: string;
		expandedSections: string[];
		detail: PathStateResourceDetailState | null;
		surfaces: PathStateSurfacesState | null;
	},
): PathStateWorkspaceSnapshot {
	const focusedResource = state.focusedResource
		? resourceRefFromSummary(state.focusedResource)
		: null;
	const restoreTargetResource = focusedResource ??
		(state.restoreTargetResource
			? resourceRefFromSummary(state.restoreTargetResource)
			: null);
	return {
		workspaceId: path.workspaceId,
		selectedNode: state.selectedNode,
		expandedSections: path.expandedSections,
		viewMode: state.viewMode,
		resourceInitialSearch: state.resourceInitialSearch,
		resourceInitialGitOpsFilter: state.resourceInitialGitOpsFilter,
		resourceInitialHealthFilter: state.resourceInitialHealthFilter,
		resourceNamespaceOverride: state.resourceNamespaceOverride,
		namedView: state.namedView?.view ?? null,
		focusedResource,
		restoreTargetResource,
		targetHelmRelease: state.targetHelmRelease,
		targetGitOpsApplication: state.targetGitOpsApplication,
		// Application focus is not serialized. Its picker must not become the general resource scope.
		resources: state.resourceGitOpsFocusApplication ? null : state.resourceBrowserPathState,
		detail: path.detail,
		surfaces: path.surfaces,
	};
}

export function viewModeForTreeNode(nodeId: TreeNodeId | null): WorkspaceViewMode {
	if (!nodeId) return "resources";
	if (nodeId.type === "section" && nodeId.section === "workspaceOverview") {
		return "overview";
	}
	if (nodeId.section === "fleet") return "fleet";
	if (nodeId.section === "manifests") return "manifests";
	if (nodeId.section === "argo") return "argo";
	if (nodeId.section === "helm") return "helm";
	if (nodeId.section === "rbac") return "rbac";
	const scope = resolveTreeScope(nodeId);
	if (scope.argoMode) return "argo";
	if (scope.helmMode) return "helm";
	if (scope.incidentMode) return "incidents";
	if (scope.portForwardMode) return "portForwards";
	if (scope.rbacMode) return "rbac";
	return "resources";
}

export function treeNodeForResource(resource: ResourceSummary): TreeNodeId {
	return {
		type: "kind",
		section: sectionForKind(resource.kind),
		namespace: resource.namespace ?? undefined,
		kind: resource.kind,
	};
}

function sectionForKind(kind: string): SectionName {
	for (const section of Object.keys(SECTIONS).filter(isSectionName)) {
		if (SECTIONS[section].children.some((child) => child === kind)) return section;
	}
	return "discovered";
}
