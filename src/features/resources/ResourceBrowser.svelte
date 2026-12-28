<script lang="ts">
	import { untrack } from "svelte";
	import ResourceScopeWarnings from "./ResourceScopeWarnings.svelte";
	import ResourceLiveStatusMenu from "@/components/ResourceLiveStatusMenu.svelte";
	import { markStartup } from "@/lib/startup-marks";
	import FriendlyError from "@/components/FriendlyError.svelte";
	import LoadingState from "@/components/design/LoadingState.svelte";
	import ResourceEmpty from "./ResourceEmpty.svelte";
	import { Spinner } from "@/components/ui/svelte";
	import ResourceBrowserMapPane from "./ResourceBrowserMapPane.svelte";
	import ResourceTablePane from "./ResourceTablePane.svelte";
	import { argoApplicationInspection } from "@/lib/argo-application-inspection.svelte";
	import { loadingDelay } from "@/lib/loading-delay.svelte";
	import ArgoApplicationWorkspaceHeader from "@/features/gitops/ArgoApplicationWorkspaceHeader.svelte";
	import {
		argoResourceCounts,
		argoResourceIdentityKey,
		filterWorkspaceResourcesByArgo,
		type ArgoResourceFilter,
	} from "@/features/gitops/argo-workspace-model";
	import type { ArgoApplicationSummary } from "@/lib/gitops-types";
	import type { ResourceGrouping } from "@/lib/settings";
	import { settingsStore } from "@/lib/settings-store";
	import { resourceKindOrder } from "@/lib/resource-kind-order";
	import type { PathStateResourceBrowserState } from "@/lib/path-state";
	import { createTauriClient } from "@/lib/tauri";
	import type { ResourceKindSelection, ResourceSummary } from "@/lib/types";
	import type { WorkspaceReadContext } from "@/lib/workspaceReadContext";
	import { findResourceIndex, resourceKey } from "@/lib/resource-identity";
	import { PAGE_SIZE } from "./constants";
	import { kindFetchKeys, kindKey, kindLabel, sameKinds } from "@/lib/kind-identity";
	import { contextsLoadingNotice } from "./contextResults";
	import type { HealthFilter } from "./helpers";
	import ResourceBrowserTopBar from "./ResourceBrowserTopBar.svelte";
	import {
		allKindOptions,
		filterResourcesByKinds,
		createTableTopologyFilter,
		type KindPickerSelection,
		nextNamespaceSelection,
		syncedTopologyNodeId as resolveSyncedTopologyNodeId,
		topologyLinkKinds,
	} from "./resourceBrowserModel";
	import NamedViewNotice from "@/features/named-views/NamedViewNotice.svelte";
	import { isPrinterSortColumn, printerSortMissing, printerSortName } from "@/lib/printer-columns";
	import { viewChanged } from "@/features/named-views/current-question";
	import { namedViewNotices } from "@/features/named-views/named-view-notices";
	import { type NamedView, namedViewContexts, namespacesInWorkspace, type TemporaryContext } from "@/lib/named-views";
	import { parseResourceQuery, unreadScopeHints } from "./resourceQuery";
	import { resourceBrowserGroups } from "./resourceBrowserGroups.svelte";
	import { resourceBrowserScope } from "./resourceBrowserScope.svelte";
	import { resourceBrowserReads } from "./resourceBrowserReads.svelte";
	import {
		buildResourceTableDisplayFromMembership,
		buildResourceTableMembership,
		effectiveResourceSort,
		sortResourceTableRows,
		buildResourceTablePage,
		buildResourceTableProjection,
	} from "./resourceTableModel";
	import { createResourceTableEntryBuilder } from "./resourceTableEntries";

	let {
		client: providedClient,
		onCompareRows,
		workspaceReadContext,
		initialNamespaces,
		initialKinds,
		initialKindSelection = null,
		onKindSelectionChange,
		availableKinds = initialKinds,
		defaultKinds = initialKinds,
		kindScopeLocked = false,
		onBackToKinds,
		selectAddedKinds = true,
		customResourcesEnabled = true,
		customResourcesStatus = null,
		initialSearch = "",
		initialGitOpsFilter = "",
		initialHealthFilter = "all",
		gitOpsFocusApplication = null,
		targetResource,
		selectedResource = null,
		title,
		initialPathState = null,
		namedView = null,
		temporaryContext = null,
		onManageViews,
		onKindsIncomplete,
		onRestoreView = () => {},
		pinnedResourceKeys = [],
		onResourceSelect = () => {},
		onResourcePinToggle = () => {},
		onScopeChange = (apply: () => void, valid?: () => boolean) => { if (!valid || valid()) apply(); },
		onArgoApplicationInspect = () => {},
		onPathStateChange = () => {},
	}: {
		client?: import("@/lib/tauri").TauriClient;
		workspaceReadContext: WorkspaceReadContext;
		initialNamespaces: string[];
		initialKinds: ResourceKindSelection[];
		initialKindSelection?: KindPickerSelection | null;
		onKindSelectionChange?: (selection: KindPickerSelection) => void;
		availableKinds?: ResourceKindSelection[];
		/** The workspace's default kinds. A selection that leaves one out also maps resources one edge from the selected kinds. */
		defaultKinds?: ResourceKindSelection[];
		kindScopeLocked?: boolean;
		onBackToKinds: (namespaces: string[] | undefined, search: string, gitOpsFilter: string, health: HealthFilter) => void;
		/** Whether available kinds beyond the initial ones, such as discovered custom kinds, join the selection. */
		selectAddedKinds?: boolean;
		customResourcesEnabled?: boolean;
		customResourcesStatus?: string | null;
		initialSearch?: string;
		initialGitOpsFilter?: string;
		initialHealthFilter?: HealthFilter;
		gitOpsFocusApplication?: ArgoApplicationSummary | null;
		targetResource?: ResourceSummary | null;
		onCompareRows: (rows: ResourceSummary[]) => void;
		selectedResource?: ResourceSummary | null;
		title: string;
		initialPathState?: PathStateResourceBrowserState | null;
		namedView?: { view: NamedView; revision: number } | null;
		temporaryContext?: TemporaryContext | null;
		onManageViews?: () => void;
		/** Every kind is selected, and whether some of them are not known, so the selection lacks them. */
		onKindsIncomplete?: (incomplete: boolean) => void;
		onRestoreView?: (view: NamedView) => void;
		pinnedResourceKeys?: string[];
		onResourceSelect?: (resource: ResourceSummary, source?: "explicit" | "restore") => void;
		onResourcePinToggle?: (resource: ResourceSummary) => void;
		/** Commit the new scope only after the open detail can close. */
		onScopeChange?: (apply: () => void, valid?: () => boolean) => void;
		onArgoApplicationInspect?: (app: ArgoApplicationSummary) => void;
		onPathStateChange?: (state: PathStateResourceBrowserState) => void;
	} = $props();
	// svelte-ignore state_referenced_locally -- The mounted browser owns one fixed transport.
	const client = providedClient ?? createTauriClient();

	const scope = resourceBrowserScope({
		get initialNamespaces() { return initialNamespaces; },
		get initialKinds() { return initialKinds; },
		get initialKindSelection() { return initialKindSelection; },
		get availableKinds() { return availableKinds; },
		get initialSearch() { return initialSearch; },
		get initialGitOpsFilter() { return initialGitOpsFilter; },
		get initialHealthFilter() { return initialHealthFilter; },
		get gitOpsFocusApplication() { return gitOpsFocusApplication; },
		get kindScopeLocked() { return kindScopeLocked; },
		get initialPathState() { return initialPathState; },
		get workspaceContexts() { return workspaceReadContext.clusterContexts; },
		get namedView() { return namedView; },
		get selectAddedKinds() { return selectAddedKinds; },
		get customResourcesEnabled() { return customResourcesEnabled; },
	}, () => resourcesQuery.isSuccess && !resourcesQuery.isPlaceholderData,
		(state) => onPathStateChange(state), () => tableModel.safePageIndex);
	let hideHistoricalReplicaSets = $state(false);
	let appliedTargetResourceKey = $state("");
	const showFullTopologyOnSelection = $derived($settingsStore.showFullTopologyOnSelection);

	const clusterContext = $derived(workspaceReadContext.clusterContext);
	const sourceReady = $derived(workspaceReadContext.sourceReady);
	const readNamespaces = $derived(namedView
		? namespacesInWorkspace(scope.selectedNamespaces, workspaceReadContext.namespaceScope)
		: scope.selectedNamespaces);
	// No fetch keys means no reads, so a view outside the workspace's namespaces never reads unscoped.
	const fetchKeys = $derived(readNamespaces ? kindFetchKeys(readNamespaces, scope.selectedKinds) : []);
	const focusedArgo = argoApplicationInspection(client, () => ({
		readContext: workspaceReadContext,
		application: gitOpsFocusApplication,
	}));
	// One opening of a view. Renaming the view is not another opening.
	const openedViewKey = $derived(namedView ? `${namedView.view.id}:${namedView.revision}` : null);
	// A group opened in the table follows the graph, so the graph stays current with the map closed.
	let groupInTable = $state(false);
	const reads = resourceBrowserReads(client, () => ({
		readContext: workspaceReadContext, fetchKeys, namespaces: readNamespaces ?? scope.selectedNamespaces, topologyMode: scope.topologyMode, mapPanelOpen: scope.mapPanelOpen || groupInTable,
		tablePanelOpen: scope.tablePanelOpen, customResourcesEnabled, focusedApplication: gitOpsFocusApplication, openedView: openedViewKey,
	}));
	const live = reads.live;
	// The Context column, filter and search show only when the workspace has more than one context.
	const multiContext = $derived(reads.contexts.length > 1);
	$effect(() => {
		if (sourceReady && reads.namespacesReady && reads.kindsReady) markStartup("base-scope-ready");
	});
	const resourcesQuery = $derived(reads.scope);
	const topologyQuery = reads.topology;
	const updatesCurrent = $derived(reads.freshness.tableCurrent);
	const mapUpdatesCurrent = $derived(reads.freshness.mapCurrent);
	const notice = $derived(reads.freshness.notice);

	const namespaceOptions = $derived(reads.namespaces);
	const kindOptions = $derived(
		kindScopeLocked
			? [...initialKinds]
			: allKindOptions(customResourcesEnabled ? reads.kinds : []),
	);
	$effect.pre(() => {
		if (scope.kindMode === "all" && !sameKinds(scope.selectedKinds, kindOptions)) {
			scope.selectedKinds = [...kindOptions];
		}
	});
	const kindsIncomplete = $derived(scope.kindMode === "all" && customResourcesEnabled && !reads.kindsReady);
	$effect(() => onKindsIncomplete?.(kindsIncomplete));
	const selectedNamespaceSet = $derived(new Set(scope.selectedNamespaces));
	const selectedKindSet = $derived(new Set(scope.selectedKinds.map(kindKey)));
	const scopedRows = $derived(
		filterResourcesByKinds(resourcesQuery.data?.resources ?? [], scope.selectedKinds),
	);
	$effect(() => {
		onCompareRows(resourcesQuery.isPlaceholderData ? [] : scopedRows);
		return () => onCompareRows([]);
	});

	const focusedArgoResources = $derived(focusedArgo.current.data?.resources ?? []);
	const focusedArgoFilterSummary = $derived(
		gitOpsFocusApplication && focusedArgo.current.data
			? argoResourceCounts(focusedArgoResources)
			: null,
	);
	const focusedArgoResourceKeys = $derived(
		new Set(
			focusedArgoResources
				.map(argoResourceIdentityKey)
				.filter((key): key is string => key !== null),
		),
	);
	const tableRows = $derived(
		gitOpsFocusApplication
			? filterWorkspaceResourcesByArgo(
					scopedRows,
					focusedArgoResources,
					scope.argoResourceFilter,
				)
			: scopedRows,
	);
	let firstResourceRowsMarked = false;
	$effect(() => {
		if (firstResourceRowsMarked) return;
		if (scope.tablePanelOpen && resourcesQuery.isSuccess && !resourcesQuery.isPlaceholderData && tableModel.entries.some((entry) => entry.type === "resource")) {
			markStartup("first-resource-rows");
			firstResourceRowsMarked = true;
		}
	});
	const tableProjection = $derived(buildResourceTableProjection(tableRows, multiContext));
	// The filter chips edit the search by position, so they follow the text itself. Only the rows wait for a frame.
	const query = $derived(parseResourceQuery(scope.search));
	const queryHints = $derived(unreadScopeHints(query, {
		kinds: scope.selectedKinds.map(kindLabel), namespaces: scope.selectedNamespaces, contexts: reads.contexts,
	}));
	// Rows grow older without a new read, so an age filter is checked again.
	let ageTick = $state(0);
	const filtersAge = $derived(query.terms.some((term) => term.field === "age"));
	$effect(() => {
		if (!filtersAge) return;
		const timer = window.setInterval(() => (ageTick = Date.now()), 15_000);
		return () => window.clearInterval(timer);
	});
	const viewReads = $derived(reads.contexts
		.filter((context) => !scope.contextFilter.length || scope.contextFilter.includes(context))
		.map((context) => reads.rowReads.get(context)));
	const viewRowsRead = $derived(viewReads.every((read) => read?.complete));
	const lostViewSort = $derived.by(() => {
		const column = namedView?.view.sort.column;
		if (!column || !isPrinterSortColumn(column) || !viewRowsRead) return null;
		const rows = scope.contextFilter.length ? scopedRows.filter((row) => scope.contextFilter.includes(row.cluster)) : scopedRows;
		return printerSortMissing(rows, column) ? column : null;
	});
	$effect(() => {
		if (!lostViewSort || scope.sortColumn !== lostViewSort || !viewReads.every((read) => read?.idle)) return;
		scope.sortColumn = "name";
		scope.sortDesc = false;
	});
	const viewNotices = $derived(namedView ? namedViewNotices(namedView.view, {
		workspaceContexts: workspaceReadContext.clusterContexts, contextFilter: scope.contextFilter, temporaryContext, namespaceNames: reads.namespaceNames,
		workspaceNamespaces: workspaceReadContext.namespaceScope,
		selectedNamespaces: scope.selectedNamespaces, customResourcesEnabled,
		servedKinds: reads.kindsReady ? reads.kinds : null,
		ownerMissing: Boolean(scope.gitOpsFilter) && scope.gitOpsFilter === namedView.view.gitOpsOwner
			&& resourcesQuery.isSuccess && !resourcesQuery.isPlaceholderData
			&& !tableProjection.gitOpsFilters.some(({ key }) => key === scope.gitOpsFilter),
		lostSortColumn: lostViewSort && scope.sortColumn === "name" && !scope.sortDesc ? printerSortName(lostViewSort) : null,
	}) : []);
	const viewEdited = $derived(namedView !== null && viewChanged(namedView.view, {
		browser: scope, contexts: workspaceReadContext.clusterContexts, namespaceLimits: workspaceReadContext.namespaceScope,
		customResourcesEnabled, sortLost: lostViewSort !== null || !viewRowsRead,
	}));
	function restoreView() {
		if (!namedView) return;
		// The button goes away with the change, so the focus moves to the page first.
		browserElement?.focus({ preventScroll: true });
		onRestoreView(namedView.view);
	}
	// The map shows one context, so a view that leaves out the primary one opens on its own first context.
	// Only an opening moves it: later changes to the workspace keep the context the user picked.
	$effect(() => {
		if (openedViewKey === null) return;
		untrack(() => {
			if (!namedView) return;
			const { view } = namedView;
			const [context] = namedViewContexts(view, workspaceReadContext.clusterContexts).available;
			if (context) reads.selectMapContext(context);
		});
	});
	const allMembership = $derived(buildResourceTableMembership(tableProjection, {
		search: scope.filterSearch, gitOpsFilter: scope.gitOpsFilter, healthFilter: scope.healthFilter, contextFilter: new Set(scope.contextFilter),
	}, Math.max(ageTick, Date.now())));
	const groups = resourceBrowserGroups(() => ({
		topology: topologyQuery.data, context: reads.mapContext, scopedRows, membership: allMembership,
		failures: resourcesQuery.data?.failures ?? [], selectedResource, stale: mapStaleShown,
		scopeKey: JSON.stringify([reads.mapContext, scope.topologyMode, scope.selectedNamespaces]),
	}), () => { scope.tablePanelOpen = true; scope.pageIndex = 0; });
	const membership = $derived(groups.tableMembership);
	$effect(() => { groupInTable = groups.tableGroup !== null; });
	const tableSort = $derived(effectiveResourceSort(membership.filteredRows, { id: scope.sortColumn, desc: scope.sortDesc }));
	const sortedRows = $derived(sortResourceTableRows(
		membership.filteredRows, tableSort, reads.contexts,
		scope.sortColumn === "cpu" || scope.sortColumn === "memory" ? reads.metricsIndex : undefined,
	));
	const tableDisplay = $derived(buildResourceTableDisplayFromMembership(membership, sortedRows, {
		preferredGitOpsResourceKeys: gitOpsFocusApplication ? focusedArgoResourceKeys : undefined,
		grouping: $settingsStore.resourceGrouping,
		kindOrder: resourceKindOrder($settingsStore.resourceKindLanes),
	}));
	const tablePage = $derived(buildResourceTablePage(tableDisplay, scope.pageIndex));
	const buildPageEntries = createResourceTableEntryBuilder();
	const tableModel = $derived({
		...tablePage,
		entries: buildPageEntries(tablePage, scope.collapsedGroups, selectedResource),
	});
	// Kinds found later join "all" without a change of scope.
	const selectionScopeKey = $derived(JSON.stringify([
		workspaceReadContext.workspaceId, workspaceReadContext.kubeconfigSourceKey, reads.contexts, readNamespaces,
		scope.kindMode === "all" ? "all" : scope.selectedKinds.map(kindKey), gitOpsFocusApplication?.namespace, gitOpsFocusApplication?.name,
	]));
	const filterTableTopology = createTableTopologyFilter();
	const topology = $derived(filterTableTopology(
		groups.mapSource.topology, groups.mapSource.rows, hideHistoricalReplicaSets,
		topologyLinkKinds(scope.selectedKinds, defaultKinds),
	));
	function setGrouping(grouping: ResourceGrouping) {
		$settingsStore.setResourceGrouping(grouping);
		revealSelectedPage();
	}
	function revealSelectedPage() {
		if (!selectedResource) return;
		const selected = tableDisplay.rowForResource(selectedResource);
		const index = selected ? tableDisplay.displayRows.indexOf(selected) : -1;
		if (index >= 0) scope.pageIndex = Math.floor(index / PAGE_SIZE);
	}
	const syncedTopologyNodeId = $derived(
		resolveSyncedTopologyNodeId({
			selectedTopologyNodeId: scope.selectedTopologyNodeId,
			selectedResource,
			topologyNodes: topology?.nodes,
		}),
	);
	const targetResourceKey = $derived(
		targetResource ? resourceKey(targetResource) : "",
	);
	const loading = loadingDelay(
		() =>
			Boolean(clusterContext) &&
			fetchKeys.length > 0 &&
			(!sourceReady || (resourcesQuery.isPending && !resourcesQuery.isPlaceholderData)),
	);
	const contextsLoading = loadingDelay(() => resourcesQuery.loadingContexts.length > 0);
	const contextsLoadingText = $derived(contextsLoadingNotice(resourcesQuery.loadingContexts));
	const staleNoticeDelayMs = 1500;
	const staleNoticeMinVisibleMs = 1000;
	const tableStalePending = $derived(notice.table !== null && !notice.table.current && !notice.table.error
		&& notice.table.status !== "partial" && notice.table.status !== "polling");
	const mapStalePending = $derived(notice.map !== null && !notice.map.current && !notice.map.failed && !notice.map.error
		&& (!notice.map.sharesTableError || notice.map.status === "reconnecting" || notice.map.status === "connecting")
		&& notice.map.status !== "partial" && notice.map.status !== "polling");
	const tableStale = loadingDelay(() => tableStalePending, staleNoticeDelayMs, staleNoticeMinVisibleMs);
	const mapStale = loadingDelay(() => mapStalePending, staleNoticeDelayMs, staleNoticeMinVisibleMs);
	const mapStaleShown = $derived(Boolean(notice.map && (notice.map.failed || notice.map.error || notice.map.sharesTableError || mapStale.shown)));
	// Narrow the wording as soon as the panel that is still stale can keep the banner visible.
	const onlyTableStale = $derived(tableStalePending && tableStale.shown && !mapStalePending);
	const onlyMapStale = $derived(mapStalePending && mapStale.shown && !tableStalePending);
	$effect(() => {
		if (onlyTableStale) mapStale.releaseHold();
		if (onlyMapStale) tableStale.releaseHold();
	});
	type NoticeKind = "refreshFailed" | "topologyFailed" | "partial" | "polling" | "stale";
	const tableNotice = $derived(notice.table && (notice.table.error
		? "refreshFailed"
		: watchNotice(notice.table.status, tableStale.shown && !onlyMapStale)));
	const mapWatchNotice = $derived(notice.map && watchNotice(notice.map.status, mapStale.shown && !onlyTableStale));
	const mapNotice = $derived.by((): NoticeKind | null => {
		if (!notice.map) return null;
		if (notice.map.failed) return "topologyFailed";
		if (notice.map.error) return "refreshFailed";
		return mapWatchNotice === tableNotice ? null : mapWatchNotice;
	});
	const sharedNotice = $derived(notice.map?.sharesTableError || (!mapNotice && tableNotice === mapWatchNotice));
	const watchFooter = $derived.by(() => {
		if (tableNotice !== "stale" && mapNotice !== "stale") return null;
		if ((!notice.table || notice.table.current) && (!notice.map || notice.map.current)) {
			return "Live updates restored.";
		}
		if (tableNotice === "stale") return noticeText("stale", notice.map && !sharedNotice ? "Table" : undefined);
		return noticeText("stale", notice.table ? "Map" : undefined);
	});
	let mapNoticeElement = $state<HTMLDivElement>();
	let mapPanelElement = $state<HTMLDivElement>();
	let tableNoticeElement = $state<HTMLDivElement>();
	let tableHeadingElement = $state<HTMLHeadingElement>();
	let browserElement = $state<HTMLDivElement>();

	function watchNotice(status: string, stale: boolean): NoticeKind | null {
		if (status === "partial" || status === "polling") return status;
		return stale ? "stale" : null;
	}

	function noticeText(kind: NoticeKind, panel?: "Table" | "Map") {
		const activity = panel ? `${panel} activity indicators` : "Activity indicators";
		switch (kind) {
			case "refreshFailed": return `Refresh failed. Showing last observed state. ${activity} are paused until live updates recover.`;
			case "topologyFailed": return "Showing last observed graph. Map activity indicators are paused until the map refreshes.";
			case "partial": return `Live updates are limited. Readable resources without watch access refresh periodically. ${activity} are paused.`;
			case "polling": return `Live updates are unavailable. Readable resources refresh periodically. ${activity} are paused.`;
			case "stale": return `Showing last observed state. ${activity} are paused until live updates recover.`;
		}
	}
	const resourceError = $derived(
		workspaceReadContext.sourceError
			? workspaceReadContext.sourceError
			: resourcesQuery.isError
				? resourcesQuery.error
				: null,
	);
	const errorReplacesBrowser = $derived(Boolean(resourceError && (!resourcesQuery.data || workspaceReadContext.sourceError)));
	// With every kind unchecked the top bar stays, so the kind picker can bring one back without a scope reset.
	const topBarShown = $derived(Boolean(clusterContext) && (fetchKeys.length === 0 || kindScopeLocked || (!errorReplacesBrowser && !loading.active)));
	const panelsShown = $derived(Boolean(clusterContext) && fetchKeys.length > 0 && !errorReplacesBrowser && !loading.active);

	$effect.pre(() => {
		const focused = document.activeElement;
		const mapMounted = panelsShown && scope.mapPanelOpen;
		const tableMounted = panelsShown && scope.tablePanelOpen;
		const hasMapDetails = mapMounted && mapNotice === "refreshFailed";
		if (!hasMapDetails && mapNoticeElement?.contains(focused)) {
			(mapMounted ? mapPanelElement : browserElement)?.focus({ preventScroll: true });
		}
		if (!(tableMounted && tableNotice && notice.table?.error) && tableNoticeElement?.contains(focused)) {
			(tableMounted ? tableHeadingElement : browserElement)?.focus({ preventScroll: true });
		}
	});

	$effect(() => {
		if (!targetResourceKey) {
			appliedTargetResourceKey = "";
			return;
		}
		if (
			appliedTargetResourceKey === targetResourceKey ||
			!resourcesQuery.isSuccess ||
			resourcesQuery.isPlaceholderData
		) return;
		if (!targetResource) return;
		const rowIndex = findResourceIndex(tableModel.displayRows, targetResource, (row) => row);
		if (rowIndex < 0) return;
		const matchedResource = tableModel.displayRows[rowIndex];
		onResourceSelect(matchedResource, "restore");
		scope.selectedTopologyNodeId = null;
		scope.pageIndex = Math.max(0, Math.floor(rowIndex / PAGE_SIZE));
		appliedTargetResourceKey = targetResourceKey;
	});

	function selectNamespaces(selection: () => string[], valid?: () => boolean) {
		onScopeChange(() => {
			scope.selectedNamespaces = selection();
			scope.namespacesEdited = true;
			scope.pageIndex = 0;
			scope.selectedTopologyNodeId = null;
		}, valid);
	}

	function toggleNamespace(namespace: string, checked: boolean) {
		selectNamespaces(() => nextNamespaceSelection(
			scope.selectedNamespaces,
			namespaceOptions.map((option) => option.name),
			namespace,
			checked,
		), () => !checked || namespaceOptions.some((option) => option.name === namespace));
	}

	function toggleKind(kind: ResourceKindSelection, checked: boolean) {
		const key = kindKey(kind);
		applyKindSelection(() => {
			const selected = scope.kindMode === "all" ? kindOptions : scope.selectedKinds;
			if (!checked) return selected.filter((item) => kindKey(item) !== key);
			const option = kindOptions.find((item) => kindKey(item) === key);
			if (!option) return null;
			return selected.some((item) => kindKey(item) === key) ? selected : [...selected, option];
		}, () => !checked || kindOptions.some((item) => kindKey(item) === key));
	}

	function applyKindSelection(next: () => KindPickerSelection | null, valid?: () => boolean) {
		onScopeChange(() => {
			const selection = next();
			if (selection === null) return;
			scope.kindMode = selection === "all" ? "all" : "explicit";
			scope.selectedKinds = selection === "all" ? [...kindOptions] : selection;
			onKindSelectionChange?.(selection);
			scope.pageIndex = 0;
			scope.selectedTopologyNodeId = null;
		}, valid);
	}

	function selectHealth(filter: HealthFilter) {
		scope.healthFilter = filter;
		scope.pageIndex = 0;
	}

	function selectArgoResource(filter: ArgoResourceFilter) {
		scope.argoResourceFilter = scope.argoResourceFilter === filter ? "none" : filter;
		scope.pageIndex = 0;
	}

	function clearFilters() {
		scope.search = "";
		scope.contextFilter = [];
		scope.gitOpsFilter = "";
		scope.healthFilter = "all";
		scope.argoResourceFilter = "none";
		scope.pageIndex = 0;
		groups.clearTableGroup();
	}

	function setGitOpsFilter(value: string) {
		scope.gitOpsFilter = value === "__all" ? "" : value;
		scope.pageIndex = 0;
	}

	function selectResource(resource: ResourceSummary) {
		scope.selectedTopologyNodeId = null;
		onResourceSelect(resource, "explicit");
	}

	function selectTopologyResource(nodeId: string, resource: ResourceSummary | null) {
		scope.selectedTopologyNodeId = nodeId;
		if (resource) onResourceSelect(resource, "explicit");
	}

	function closeMapPanel() {
		scope.mapPanelOpen = false;
		scope.selectedTopologyNodeId = null;
	}
</script>

{#snippet refreshControls()}
	{#key live.key}
		<ResourceLiveStatusMenu {live} disabled={!sourceReady || !clusterContext} />
	{/key}
{/snippet}

{#snippet observationNotice(label: string, error: unknown, context?: string)}
	{#if error}
		<details class="rounded-md border border-amber-500/30 text-xs text-amber-700 dark:text-amber-300" data-refresh-error>
			<summary class="cursor-pointer px-3 py-2"><span role="status">{label}</span></summary>
			<div class="px-3 pb-3">
				{#if context}<p class="pb-2">Context {context}</p>{/if}
				<FriendlyError {error} context={{ operation: "resourcesLoad", fallbackTitle: "Resource refresh failed. Retrying." }} />
			</div>
		</details>
	{:else}
		<p role="status" class="rounded-md border border-amber-500/30 px-3 py-2 text-xs text-amber-700 dark:text-amber-300">{label}</p>
	{/if}
{/snippet}

<div class="flex h-full min-h-0 min-w-0 flex-col gap-3" bind:this={browserElement} tabindex="-1">
	{#if namedView}<NamedViewNotice name={namedView.view.name} notices={viewNotices} changed={viewEdited} onRestore={restoreView} />{/if}
	{#if resourcesQuery.data && !resourcesQuery.isPlaceholderData}
		<ResourceScopeWarnings failures={resourcesQuery.data?.failures ?? []} contextFailures={resourcesQuery.contextFailures} contextRefreshFailed={resourcesQuery.isError} />
	{/if}
	{#if contextsLoading.shown && resourcesQuery.loadingContexts.length > 0}
		<p role="status" class="flex items-center gap-2 text-xs text-muted-foreground" data-contexts-loading>
			<Spinner class="size-3.5" />
			<span>{contextsLoadingText}</span>
		</p>
	{/if}
	{#if !topBarShown && (!clusterContext || (fetchKeys.length > 0 && (resourceError || loading.active)))}
		<div class="flex justify-end">{@render refreshControls()}</div>
	{/if}
	{#if gitOpsFocusApplication}
		<ArgoApplicationWorkspaceHeader
			app={gitOpsFocusApplication}
			inspector={focusedArgo.current.data ?? null}
			managedResources={focusedArgoResources}
			loading={focusedArgo.current.loading}
			refreshing={focusedArgo.current.refreshing}
			refreshDisabled={!focusedArgo.current.ready}
			error={focusedArgo.current.error}
			onRefresh={focusedArgo.refresh}
			onInspect={onArgoApplicationInspect}
		/>
	{/if}

	{#if topBarShown}
		<ResourceBrowserTopBar
			{kindScopeLocked}
			onBackToKinds={() => onBackToKinds(
				!scope.namespacesEdited && !initialNamespaces.length ? undefined : [...scope.selectedNamespaces],
				scope.search, scope.gitOpsFilter, scope.healthFilter)}
			selectedNamespaces={scope.selectedNamespaces} selectedKinds={scope.selectedKinds}
			namespaceOptions={namespaceOptions}
			kindOptions={kindOptions}
			selectedNamespaceSet={selectedNamespaceSet}
			selectedKindSet={selectedKindSet}
			healthSummary={tableModel.healthSummary}
			healthFilter={scope.healthFilter}
			bind:search={scope.search}
			{query} {queryHints} {onManageViews}
			gitOpsFilter={scope.gitOpsFilter}
			gitOpsFilters={tableModel.gitOpsFilters}
			argoSummary={focusedArgoFilterSummary}
			argoFilter={scope.argoResourceFilter}
			{hideHistoricalReplicaSets}
			metricsCard={reads.metricsCard}
			contexts={reads.contexts}
			contextFilter={scope.contextFilter}
			onContextFilterChange={(next) => { scope.contextFilter = next; scope.pageIndex = 0; }}
			{customResourcesStatus}
			{refreshControls}
			onAllNamespacesSelect={() => selectNamespaces(() => [])}
			onAllKindsSelect={() => applyKindSelection(() => "all")}
			onNamespaceToggle={toggleNamespace}
			onKindToggle={toggleKind}
			onHealthSelect={selectHealth}
			onArgoFilterSelect={selectArgoResource}
			onHideHistoricalReplicaSetsChange={(hide) => (hideHistoricalReplicaSets = hide)}
			onGitOpsFilterChange={setGitOpsFilter}
			onClearFilters={clearFilters}
		/>
	{/if}
	{#if !clusterContext}
		<ResourceEmpty title="No cluster context" description="Select a workspace with a cluster context." />
	{:else if fetchKeys.length === 0}
		<ResourceEmpty title="No resource scope" description={readNamespaces ? "Select at least one kind." : "No resources match current scope and filters."} />
	{:else if resourceError && errorReplacesBrowser}
		<FriendlyError
			error={resourceError}
			context={{ operation: "resourcesLoad", fallbackTitle: "Failed to load resources" }}
		/>
	{:else if loading.active}
		{#if loading.shown}
			<LoadingState compact label="Loading resources" />
		{:else}
			<div class="min-h-[var(--kc-empty-height)]"></div>
		{/if}
	{:else}
		{#if tableNotice && tableNotice !== "stale"}
			{@const label = noticeText(tableNotice, notice.map && !sharedNotice ? "Table" : undefined)}
			<div class="contents" bind:this={tableNoticeElement}>
				{@render observationNotice(label, notice.table?.error, notice.table?.context)}
			</div>
		{/if}
		{#if mapNotice && mapNotice !== "stale"}
			<div class="contents" bind:this={mapNoticeElement}>
				{@render observationNotice(noticeText(mapNotice, notice.table || notice.map?.error ? "Map" : undefined), notice.map?.error)}
			</div>
		{/if}
		<div
			class={scope.mapPanelOpen && scope.tablePanelOpen
				? selectedResource
					? "grid min-h-[610px] min-w-0 flex-1 grid-cols-1 grid-rows-[minmax(190px,42fr)_minmax(408px,58fr)] has-[[data-map-consumers]]:grid-rows-[minmax(250px,42fr)_minmax(348px,58fr)] gap-3"
					: "grid min-h-[380px] min-w-0 flex-1 grid-cols-[minmax(0,42fr)_minmax(0,58fr)] grid-rows-[minmax(0,1fr)] gap-3"
				: scope.mapPanelOpen
					? "grid min-h-0 min-w-0 flex-1 grid-cols-[minmax(0,1fr)_3rem] gap-3"
					: scope.tablePanelOpen
						? "grid min-h-0 min-w-0 flex-1 grid-cols-[3rem_minmax(0,1fr)] gap-3"
						: "grid min-h-0 min-w-0 flex-1 grid-cols-[3rem_3rem] gap-3"}
		>
			<ResourceBrowserMapPane
				bind:mapPanelOpen={scope.mapPanelOpen} bind:mapPanelElement {topology}
				metricsIndex={reads.metricsIndex} updatesCurrent={mapUpdatesCurrent}
				isLoading={topologyQuery.isPending && !topologyQuery.data}
				isError={topologyQuery.isError && !topologyQuery.data} error={topologyQuery.error}
				mode={scope.topologyMode} selectedNodeId={syncedTopologyNodeId} {showFullTopologyOnSelection}
				onFullMapChange={$settingsStore.setShowFullTopologyOnSelection}
				groups={groups.map} fitViewKey={`${reads.topologyFitViewKey}:${groups.map.branch ?? ""}`} contexts={reads.contexts} mapContext={reads.mapContext}
				onMapContextChange={(context) => { reads.selectMapContext(context); scope.selectedTopologyNodeId = null; }}
				onModeChange={(mode) => { scope.topologyMode = mode; scope.selectedTopologyNodeId = null; }}
				onNodeSelect={selectTopologyResource} onMapToggle={closeMapPanel}
			/>
			<ResourceTablePane
				{tableModel} {setGrouping} {revealSelectedPage} bind:tablePanelOpen={scope.tablePanelOpen} bind:tableHeadingElement bind:pageIndex={scope.pageIndex}
				sort={tableSort} onSortChange={(sort) => { scope.sortColumn = sort.id; scope.sortDesc = sort.desc; }} bind:collapsedGroups={scope.collapsedGroups}
				{selectedResource} metricsIndex={reads.metricsIndex} contexts={reads.contexts} {title}
				{pinnedResourceKeys} {updatesCurrent} {selectResource} {onResourcePinToggle}
				{client} kubeconfigSourceKey={workspaceReadContext.kubeconfigSourceKey} scopeKey={selectionScopeKey} scopeRows={scopedRows}
				group={groups.tableGroup} onGroupClear={() => { groups.clearTableGroup(); scope.pageIndex = 0; }}
			/>
		</div>
		<div data-watch-notice-slot class="-mt-2 -mb-3 min-h-7 shrink-0">
			{#if watchFooter}
				<p role="status" class="rounded-md bg-amber-500/10 px-3 py-1.5 text-xs text-amber-700 dark:text-amber-300">{watchFooter}</p>
			{/if}
		</div>
	{/if}
</div>
