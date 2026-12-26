import { onMount } from "svelte";
import { markStartup } from "@/lib/startup-marks";
import { findResourceIndex, resourceKey } from "@/lib/resource-identity";
import { nodeIdToString, type TreeNodeId } from "@/lib/tree-nav";
import type { ResourceSummary } from "@/lib/types";
import type { ArgoApplicationSummary } from "@/lib/gitops-types";
import type { SavedWorkspace } from "@/lib/workspace-model";
import { getSettingsSnapshot } from "@/lib/settings-store";
import { schedulePathStateWrite, flushPathStateWrite, type LogTarget, type PathStateDetailTab, type PathStateResourceDetailState, type PathStateSurfacesState, type PathStateWorkspaceSnapshot } from "@/lib/path-state";
import { pendingWorkspaceStop } from "@/features/live-sessions/workspaceSessionGuard";
import { getSessionStopErrorReporter } from "@/features/live-sessions/openExecSessions.svelte";
import { canLeaveYamlDraft, clearYamlDraftNotice, hasBlockingDraft } from "@/features/resource-detail/yamlDraftGuard.svelte";
import { settleRecoveryOrigin } from "@/features/gitops/recovery/recovery-origin";
import { installYamlDraftCloseGuard } from "@/features/resource-detail/yamlDraftCloseGuard";
import { workspaceStore } from "@/features/workspaces/workspaceStore";
import type { HealthFilter } from "@/features/resources/helpers";
import type { KindPickerSelection } from "@/features/resources/resourceBrowserModel";
import type { IncidentFilter } from "@/features/incidents";
import { onOpenManifests } from "@/features/manifest-projects/navigation";
import { onOpenRbacVerifier, type RbacVerifierHandoff } from "@/features/rbac/handoff";
import {
	createWorkspaceNavigation, navigateWorkspace, treeNodeForResource, rememberedWorkspacePath,
	rememberWorkspacePath, workspacePathForWorkspace, workspaceNavigationSnapshot,
	type WorkspaceNavigationIntent, type WorkspaceNavigationState,
} from "./workspaceNavigation";

interface WorkspaceNavigationOptions {
	getWorkspace: () => SavedWorkspace;
	isEphemeralContextOverride: () => boolean;
	initialPathState: PathStateWorkspaceSnapshot | null;
	onPathStateConsumed: () => void;
	beginNavigation: () => () => boolean;
	onOpenLauncher: () => void;
	onChangeClusterContext: (clusterContext: string) => void;
	onViewNavigate?: () => void;
	currentTitle: () => string;
}

export function workspaceNavigationController({
	getWorkspace, isEphemeralContextOverride, initialPathState, onPathStateConsumed, beginNavigation, onOpenLauncher, onChangeClusterContext, onViewNavigate, currentTitle,
}: WorkspaceNavigationOptions) {
	const reportStopError = getSessionStopErrorReporter();
	const session = isEphemeralContextOverride() ? null : rememberedWorkspacePath(getWorkspace());
	const initialPathSnapshot = workspacePathForWorkspace(
		getWorkspace(),
		isEphemeralContextOverride() ? null : (initialPathState ?? session?.path ?? null),
	);
	let kindSelection = $state.raw<KindPickerSelection | null>(session?.kindSelection ?? null);

	function rememberPath(path: PathStateWorkspaceSnapshot) {
		rememberWorkspacePath({ context: getWorkspace().scope.clusterContext, path, kindSelection });
	}

	function rememberKinds(kinds: KindPickerSelection) {
		// An empty picker stays empty in the active browser only.
		kindSelection = kinds === "all" || kinds.length > 0 ? kinds : null;
	}

	function initialWorkspaceNavigation() {
		const initial = createWorkspaceNavigation(getWorkspace(), initialPathSnapshot);
		return isEphemeralContextOverride() ? navigateWorkspace(initial, { type: "changeCluster" }) : initial;
	}
	const initialNavigation = initialWorkspaceNavigation();
	const initialDetailPathState = initialPathSnapshot?.detail ?? null;
	const initialSurfacesPathState = initialPathSnapshot?.surfaces ?? null;
	let navigation = $state.raw<WorkspaceNavigationState>(initialNavigation);
	let disposed = false;
	let sidebarNavigationRevision = $state(0);
	let expandedSections = $state<string[]>(
		initialPathSnapshot?.expandedSections ??
			(initialNavigation.selectedNode
				? [nodeIdToString(initialNavigation.selectedNode)]
				: []),
	);
	let navigationOpen = $state(false);
	let resourceDetailPathState = $state<PathStateResourceDetailState | null>(
		initialDetailPathState,
	);
	let surfacesPathState = $state<PathStateSurfacesState | null>(
		initialSurfacesPathState,
	);
	let rbacVerifierHandoff = $state<RbacVerifierHandoff | undefined>();
	let rbacVerifierReturnNavigation = $state<WorkspaceNavigationState | null>(null);
	let rbacVerifierReturnLabel = $state<string | undefined>();
	onMount(() => {
		markStartup("workspace-ready");
		if (initialPathSnapshot) onPathStateConsumed();
		const stopRbacHandoff = onOpenRbacVerifier((handoff) => {
			applyWorkspaceNavigation({
				type: "selectNode",
				node: { type: "kind", section: "rbac", kind: "Bindings" },
			}, true, () => {
				rbacVerifierReturnNavigation = { ...navigation };
				rbacVerifierReturnLabel = `Return to ${currentTitle()}`;
				rbacVerifierHandoff = handoff;
			});
		});
		const stopManifestsHandoff = onOpenManifests(() => selectNode({ type: "section", section: "manifests" }));
		const closeNarrowNavigation = () => {
			if (window.matchMedia("(min-width: 80rem)").matches) navigationOpen = false;
		};
		window.addEventListener("resize", closeNarrowNavigation);
		window.addEventListener("pagehide", flushPathStateWrite);
		const stopYamlDraftCloseGuard = installYamlDraftCloseGuard();
		window.addEventListener("beforeunload", flushPathStateWrite);
		const flushWhenHidden = () => {
			if (document.visibilityState === "hidden") flushPathStateWrite();
		};
		document.addEventListener("visibilitychange", flushWhenHidden);
		return () => {
			disposed = true;
			clearYamlDraftNotice();
			flushPathStateWrite();
			stopRbacHandoff();
			stopManifestsHandoff();
			window.removeEventListener("resize", closeNarrowNavigation);
			window.removeEventListener("pagehide", flushPathStateWrite);
			stopYamlDraftCloseGuard();
			window.removeEventListener("beforeunload", flushPathStateWrite);
			document.removeEventListener("visibilitychange", flushWhenHidden);
		};
	});

	function returnFromRbacVerifier() {
		const target = rbacVerifierReturnNavigation;
		if (!target) return;
		applyWorkspaceNavigation({ type: "returnFromRbac", target }, false, () => {
			rbacVerifierHandoff = undefined;
			rbacVerifierReturnNavigation = null;
			rbacVerifierReturnLabel = undefined;
		});
	}

	function guardDraft(current: () => boolean, retry: () => void) {
		const valid = () => !disposed && current();
		if (canLeaveYamlDraft(() => { if (valid()) retry(); }, valid)) return true;
		// Discard may come after a stop that was already running when we asked.
		void pendingWorkspaceStop()?.catch((error) => {
			if (disposed || !current()) return;
			clearYamlDraftNotice();
			reportStopError(error instanceof Error ? error : new Error(String(error)));
		});
		return false;
	}

	function applyWorkspaceNavigation(
		intent: WorkspaceNavigationIntent, revealSidebar = true,
		onCommit?: () => void, valid?: () => boolean,
	) {
		// Path synchronization is passive. Only a new destination cancels a pending leave.
		if (intent.type === "namedViewStored" || intent.type === "updateResourceBrowserPath" || intent.type === "clearHelmTarget" || intent.type === "clearGitOpsTarget") {
			commitWorkspaceNavigation(intent, revealSidebar);
			return;
		}
		const currentRequest = beginNavigation();
		const active = () => !disposed && currentRequest() && (valid?.() ?? true);
		const retry = () => applyWorkspaceNavigation(intent, revealSidebar, onCommit, valid);
		const failed = (error: Error) => {
			if (active()) reportStopError(error);
		};
		const current = navigation.focusedResource;
		const next = navigateWorkspace(navigation, intent).focusedResource;
		const sameResource = current !== null && next !== null && resourceKey(next) === resourceKey(current);
		const leavesFocusedResource = current !== null && !sameResource;
		const commit = () => {
			onCommit?.();
			commitWorkspaceNavigation(intent, revealSidebar);
		};
		if (intent.type === "selectResource" && !leavesFocusedResource && current && hasBlockingDraft()) return;
		const canLeave = () => active() && (!leavesFocusedResource || guardDraft(active, retry));
		if (!canLeave()) return;
		// Only in-place detail updates can proceed while an approved stop is pending.
		const inPlace = sameResource && (intent.type === "inspectResource" || intent.type === "focusResource");
		const cleanup = !inPlace && pendingWorkspaceStop();
		if (cleanup) {
			void cleanup.then(() => {
				if (active()) retry();
			}, (error) => failed(error instanceof Error ? error : new Error(String(error))));
			return;
		}
		// Open sessions live in the dock, so moving inside the workspace keeps them.
		commit();
	}

	function commitWorkspaceNavigation(intent: WorkspaceNavigationIntent, revealSidebar: boolean) {
		const previousView = navigation.viewMode;
		const previousNodeId = navigation.selectedNode ? nodeIdToString(navigation.selectedNode) : null;
		const previousResource = navigation.focusedResource;
		navigation = navigateWorkspace(navigation, intent);
		const { focusedResource } = navigation;
		// Focusing the open resource again only brings its row up to date.
		const stays = intent.type !== "inspectResource" && intent.type !== "selectResource"
			&& previousResource && focusedResource && resourceKey(previousResource) === resourceKey(focusedResource);
		if (!stays) settleRecoveryOrigin(focusedResource);
		if (intent.type === "namedViewStored" && rbacVerifierReturnNavigation) {
			rbacVerifierReturnNavigation = navigateWorkspace(rbacVerifierReturnNavigation, intent);
		}
		if (intent.type === "changeCluster") kindSelection = null;
		const nextNodeId = navigation.selectedNode ? nodeIdToString(navigation.selectedNode) : null;
		if (navigation.viewMode !== previousView || nextNodeId !== previousNodeId) {
			onViewNavigate?.();
		}
		// A closed detail's tab must not carry over to the next resource opened without one.
		if (intent.type === "clearResource" || intent.type === "openResources" || intent.type === "openNamedView") resourceDetailPathState = null;
		if (revealSidebar && ["selectNode", "selectResource", "openResources", "openNamedView", "openHelmRelease", "openArgo", "openIncidents", "openPortForwards"].includes(intent.type)) {
			sidebarNavigationRevision += 1;
		}
	}

	function openLauncher() {
		const current = beginNavigation();
		if (!guardDraft(current, openLauncher)) return;
		if (!isEphemeralContextOverride()) rememberPath(currentPathState());
		onOpenLauncher();
	}

	function changeClusterContext(clusterContext: string) {
		const current = beginNavigation();
		if (clusterContext === getWorkspace().scope.clusterContext) return;
		if (!guardDraft(current, () => changeClusterContext(clusterContext))) return;
		onChangeClusterContext(clusterContext);
	}

	function currentPathState(): PathStateWorkspaceSnapshot {
		return workspaceNavigationSnapshot(navigation, {
			workspaceId: getWorkspace().id,
			expandedSections,
			detail: resourceDetailPathState,
			surfaces: surfacesPathState,
		});
	}

	$effect(() => {
		if (isEphemeralContextOverride()) return;
		const workspacePath = currentPathState();
		rememberPath(workspacePath);
		schedulePathStateWrite({
			version: 1,
			runtime: "svelte",
			launcherView: "workspaces",
			workspace: workspacePath,
		});
	});

	function openSettings() {
		applyWorkspaceNavigation({ type: "openSettings" });
	}

	function closeSettings() {
		applyWorkspaceNavigation({ type: "closeSettings" });
	}

	function openResources(
		namespace?: string | string[],
		initialSearch = "",
		initialGitOpsFilter = getWorkspace().scope.gitOpsFilter ?? getWorkspace().scope.argoAppFilter ?? "",
		initialHealthFilter: HealthFilter = "all",
		gitOpsFocusApplication: ArgoApplicationSummary | null = null,
	) {
		applyWorkspaceNavigation({
			type: "openResources",
			namespaces: namespace,
			search: initialSearch,
			gitOpsFilter: initialGitOpsFilter,
			healthFilter: initialHealthFilter,
			gitOpsFocusApplication,
		}, true, () => {
			if (namespace && !Array.isArray(namespace)) {
				workspaceStore.recordRecentNamespace(getWorkspace().id, getWorkspace().scope.clusterContext, namespace);
			}
			if (gitOpsFocusApplication) {
				workspaceStore.recordRecentApplication(
					getWorkspace().id,
					gitOpsFocusApplication.cluster,
					gitOpsFocusApplication.name,
					gitOpsFocusApplication.namespace,
				);
			}
		});
	}

	function openHelmReleaseFromResource(releaseName: string, namespace: string | null, cluster: string) {
		applyWorkspaceNavigation({
			type: "openHelmRelease",
			name: releaseName,
			namespace,
			cluster,
		});
	}

	function clearTargetHelmRelease() {
		applyWorkspaceNavigation({ type: "clearHelmTarget" });
	}

	function clearTargetGitOpsApplication() {
		applyWorkspaceNavigation({ type: "clearGitOpsTarget" });
	}

	function openArgo(argoApp?: string, namespace?: string, cluster = getWorkspace().scope.clusterContext) {
		applyWorkspaceNavigation({
			type: "openArgo",
			application: argoApp ? { name: argoApp, namespace, cluster } : undefined,
		}, true, () => {
			if (argoApp) workspaceStore.recordRecentApplication(getWorkspace().id, cluster, argoApp, namespace);
		});
	}

	function openIncidents(filter: IncidentFilter = "all") {
		applyWorkspaceNavigation({ type: "openIncidents", filter });
	}

	function openPortForwards() {
		applyWorkspaceNavigation({ type: "openPortForwards" });
	}

	function selectNode(nodeId: TreeNodeId, revealSidebar = true) {
		navigationOpen = false;
		applyWorkspaceNavigation({ type: "selectNode", node: nodeId }, revealSidebar, () => {
			if (nodeId.type === "namespace" && nodeId.namespace) {
				workspaceStore.recordRecentNamespace(getWorkspace().id, getWorkspace().scope.clusterContext, nodeId.namespace);
			}
			// Selecting Custom Resources also lists its kinds.
			const key = nodeIdToString(nodeId);
			if (nodeId.type === "section" && nodeId.section === "discovered" && !expandedSections.includes(key)) {
				expandedSections = [...expandedSections, key];
			}
		});
	}

	function selectResource(resource: ResourceSummary, nodeId: TreeNodeId) {
		applyWorkspaceNavigation({ type: "selectResource", resource, node: nodeId }, true, () =>
			workspaceStore.recordRecentResource(getWorkspace().id, resource));
	}

	function detailPathStateForTab(activeTab: PathStateDetailTab, logs?: LogTarget): PathStateResourceDetailState {
		const settings = getSettingsSnapshot();
		return {
			activeTab,
			metadataLabelsExpanded: resourceDetailPathState?.metadataLabelsExpanded ?? false,
			metadataAnnotationsExpanded: resourceDetailPathState?.metadataAnnotationsExpanded ?? false,
			selectedContainer: logs?.container ?? resourceDetailPathState?.selectedContainer ?? "",
			logPrevious: logs?.previous,
			timeRange: logs?.timeRange,
			logFilter: resourceDetailPathState?.logFilter ?? "",
			logWrapLines: resourceDetailPathState?.logWrapLines ?? true,
			logLatestFirst: resourceDetailPathState?.logLatestFirst ?? false,
			yamlViewMode: resourceDetailPathState?.yamlViewMode ?? settings.yamlViewModeDefault,
			yamlEncoding: resourceDetailPathState?.yamlEncoding ?? settings.yamlEncodingDefault,
			yamlShowFullDiff: resourceDetailPathState?.yamlShowFullDiff ?? false,
		};
	}

	function inspectResource(resource: ResourceSummary, detailTab?: PathStateDetailTab, logs?: LogTarget) {
		applyWorkspaceNavigation({ type: "inspectResource", resource }, true, () => {
			resourceDetailPathState = detailTab ? detailPathStateForTab(detailTab, logs) : null;
			workspaceStore.recordRecentResource(getWorkspace().id, resource);
		});
	}

	function focusResource(
		resource: ResourceSummary,
		source: "explicit" | "restore" = "explicit",
	) {
		if (source === "restore") {
			// Only an unopened restore target may resolve a missing API version.
			const { focusedResource, restoreTargetResource } = navigation;
			const matches = focusedResource
				? resourceKey(resource) === resourceKey(focusedResource)
				: restoreTargetResource && findResourceIndex([resource], restoreTargetResource, (row) => row) === 0;
			if (matches) {
				commitWorkspaceNavigation({ type: "focusResource", resource }, false);
			}
			return;
		}
		applyWorkspaceNavigation({ type: "focusResource", resource }, true, () =>
			workspaceStore.recordRecentResource(getWorkspace().id, resource));
	}

	function togglePinnedResource(resource: ResourceSummary) {
		workspaceStore.togglePinnedResource(getWorkspace().id, resource);
	}

	function openEntryPoint(resource: ResourceSummary) {
		selectResource(resource, treeNodeForResource(resource));
	}

	return {
		get navigation() { return navigation; },
		get kindSelection() { return kindSelection; },
		rememberKinds,
		get sidebarNavigationRevision() { return sidebarNavigationRevision; },
		get expandedSections() { return expandedSections; },
		set expandedSections(value: typeof expandedSections) { expandedSections = value; },
		get navigationOpen() { return navigationOpen; },
		set navigationOpen(value: typeof navigationOpen) { navigationOpen = value; },
		get resourceDetailPathState() { return resourceDetailPathState; },
		set resourceDetailPathState(value: typeof resourceDetailPathState) { resourceDetailPathState = value; },
		get surfacesPathState() { return surfacesPathState; },
		set surfacesPathState(value: typeof surfacesPathState) { surfacesPathState = value; },
		get rbacVerifierHandoff() { return rbacVerifierHandoff; },
		set rbacVerifierHandoff(value: typeof rbacVerifierHandoff) { rbacVerifierHandoff = value; },
		get rbacVerifierReturnNavigation() { return rbacVerifierReturnNavigation; },
		get rbacVerifierReturnLabel() { return rbacVerifierReturnLabel; },
		get initialSurfacesPathState() { return initialSurfacesPathState; },
		returnFromRbacVerifier,
		applyWorkspaceNavigation,
		openLauncher,
		changeClusterContext,
		openSettings,
		closeSettings,
		openResources,
		openHelmReleaseFromResource,
		clearTargetHelmRelease,
		clearTargetGitOpsApplication,
		openArgo,
		openIncidents,
		openPortForwards,
		selectNode,
		selectResource,
		inspectResource,
		focusResource,
		togglePinnedResource,
		openEntryPoint,
	};
}
