import { createQueries, createQuery, useQueryClient } from "@tanstack/svelte-query";
import type { ArgoApplicationTarget } from "@/lib/argo-application-inspection";
import { diagnosticLog } from "@/lib/diagnostics";
import { isCustomResourceKind, type KindFetchKey, kindKey } from "@/lib/kind-identity";
import { liveViewRefresh } from "@/lib/live-view-refresh.svelte";
import { cancelledQueryRetry } from "@/lib/query-retry";
import { readRefreshPending } from "@/lib/resource-refresh";
import { type ContextMetricsRead, metricsCard, resourceMetricIndex } from "@/lib/resource-metrics";
import { isAppError, listNamespaces, listResourceKinds, type TauriClient } from "@/lib/tauri";
import type {
	DiscoveredResourceKind,
	NamespaceSummary,
	ResourceScopeResult,
	ResourceTopology,
	TopologyMode,
} from "@/lib/types";
import type { WorkspaceReadContext } from "@/lib/workspaceReadContext";
import { mergeContextResults } from "./contextResults";
import { buildResourceBrowserReadSpecs, resourceBrowserLiveView } from "./resourceBrowserReadSpecs";

const BACKGROUND_METRICS_DELAY_MS = 1_500;

export interface ResourceBrowserReadInput {
	readContext: WorkspaceReadContext;
	fetchKeys: KindFetchKey[];
	namespaces: string[];
	topologyMode: TopologyMode;
	mapPanelOpen: boolean;
	tablePanelOpen: boolean;
	customResourcesEnabled: boolean;
	focusedApplication: ArgoApplicationTarget | null;
	/** Identifies the named view's opening, or null outside a view. */
	openedView: string | null;
}

/**
 * The Resource Browser's reads: scope rows, namespaces, kinds and metrics for every
 * workspace context, the ownership map for the one map context, and one live view
 * per context. A focused Argo CD Application reads only the primary context.
 */
export function resourceBrowserReads(client: TauriClient, input: () => ResourceBrowserReadInput) {
	const queryCache = useQueryClient().getQueryCache();
	const current = $derived(input());
	const primary = $derived(current.readContext.clusterContext);
	const sourceReady = $derived(current.readContext.sourceReady);
	const kubeconfigSourceKey = $derived(current.readContext.kubeconfigSourceKey);
	const contexts = $derived(
		current.focusedApplication || current.readContext.clusterContexts.length === 0
			? (primary ? [primary] : [])
			: [...current.readContext.clusterContexts],
	);
	let chosenMapContext = $state<string | null>(null);
	const mapContext = $derived(chosenMapContext !== null && contexts.includes(chosenMapContext) ? chosenMapContext : primary);
	const specsFor = (clusterContext: string, fetchKeys = current.fetchKeys) => buildResourceBrowserReadSpecs({
		client,
		clusterContext,
		kubeconfigSourceKey,
		fetchKeys,
		namespaces: current.namespaces,
		topologyMode: current.topologyMode,
		// Without kinds or namespaces to read, the map and metrics would read every namespace.
		mapPanelOpen: current.mapPanelOpen && current.fetchKeys.length > 0,
		sourceReady,
		customResourcesEnabled: current.customResourcesEnabled,
	});
	const baseSpecs = $derived(contexts.map((clusterContext) => ({ clusterContext, specs: specsFor(clusterContext) })));
	const kindQueries = createQueries(() => ({
		queries: baseSpecs.map(({ clusterContext, specs: spec }) => ({
			queryKey: spec.resourceKindsQueryKey,
			queryFn: () => listResourceKinds(client, clusterContext, kubeconfigSourceKey),
			enabled: spec.resourceKindsEnabled,
			staleTime: 30_000,
			retry: cancelledQueryRetry,
		})),
	}));
	// The picker merges custom kinds, but each context only lists and watches its own APIs.
	const catalogs = $derived(kindQueries.map((query) => new Set(query.data?.map(kindKey))));
	const specs = $derived(baseSpecs.map((entry, index) => {
		const fetchKeys = contexts.length === 1 ? current.fetchKeys : current.fetchKeys.filter(({ kind }) =>
			!isCustomResourceKind(kind) || catalogs[index]?.has(kindKey(kind)));
		if (fetchKeys.length === current.fetchKeys.length) return { ...entry, fetchKeys };
		return { clusterContext: entry.clusterContext, specs: specsFor(entry.clusterContext, fetchKeys), fetchKeys };
	}));
	const mapSpecs = $derived(specs.find((entry) => entry.clusterContext === mapContext)?.specs ?? specsFor(mapContext));

	// Each context keeps its own last settled rows, shown while its next read loads.
	// New query keys get new observers, so TanStack's previous data would be empty.
	const settledRows = new Map<string, ResourceScopeResult>();
	// An opened view names its scope, so rows of the scope before it are never shown under its name.
	let settledView: string | null = null;
	const keptRows = (openedView: string | null, clusterContext: string) =>
		openedView === null || openedView === settledView ? settledRows.get(clusterContext) : undefined;
	const scopeQueries = createQueries(() => {
		const { openedView } = current;
		return {
			queries: specs.map(({ clusterContext, specs: spec, fetchKeys }) => ({
				...spec.resources,
				// A disabled query must not retain the previous selection's rows.
				initialData: !fetchKeys.length && current.fetchKeys.length ? { resources: [], completedRequests: [], resourceVersions: [], failures: [] } : undefined,
				placeholderData: (previous: ResourceScopeResult | undefined) => previous ?? keptRows(openedView, clusterContext),
			})),
		};
	});
	const scope = $derived(mergeContextResults(scopeQueries.map((query, index) => ({
		clusterContext: specs[index]?.clusterContext ?? "",
		data: query.data,
		error: query.error,
		isError: query.isError,
		isPending: query.isPending,
		isPlaceholderData: query.isPlaceholderData,
	}))));
	$effect(() => {
		if (settledView !== current.openedView) {
			if (current.openedView) settledRows.clear();
			settledView = current.openedView;
		}
		const settled = new Map<string, ResourceScopeResult>();
		scopeQueries.forEach((query, index) => {
			const clusterContext = specs[index]?.clusterContext;
			if (clusterContext && query.isSuccess && !query.isPlaceholderData) settled.set(clusterContext, query.data);
		});
		for (const clusterContext of settledRows.keys()) if (!contexts.includes(clusterContext)) settledRows.delete(clusterContext);
		for (const [clusterContext, data] of settled) settledRows.set(clusterContext, data);
	});

	/**
	 * Each context's row read: whether it is complete, so that a column no row
	 * declares is really absent, and whether a newer read runs.
	 */
	const rowReads = $derived(new Map(specs.map(({ clusterContext }, index) => {
		const query = scopeQueries[index];
		// With several contexts, custom kinds are read only after the context's own catalog names them.
		const kindsKnown = contexts.length === 1 || Boolean(kindQueries[index]?.isSuccess);
		const complete = kindsKnown && Boolean(query?.isSuccess) && !query.isPlaceholderData
			&& !query.data?.failures.some(({ request }) => request.resourceKind !== undefined);
		return [clusterContext, { complete, idle: query?.fetchStatus === "idle" }];
	})));

	const namespaceQueries = createQueries(() => ({
		queries: specs.map(({ clusterContext, specs: spec }) => ({
			queryKey: spec.namespacesQueryKey,
			queryFn: () => listNamespaces(client, clusterContext, kubeconfigSourceKey),
			enabled: spec.namespacesEnabled,
			staleTime: 30_000,
			retry: false,
		})),
	}));
	const namespaces = $derived(unionBy(namespaceQueries.map((query) => query.data ?? []), (namespace: NamespaceSummary) => namespace.name));
	const namespaceNames = $derived(new Map(namespaceQueries.map((query, index) => [
		specs[index]?.clusterContext ?? "",
		{ failed: query.isError, names: query.data ? new Set(query.data.map(({ name }) => name)) : null },
	])));
	const kinds = $derived(unionBy(kindQueries.map((query) => query.data ?? []), (kind: DiscoveredResourceKind) =>
		`${kind.group}/${kind.version}/${kind.plural}/${kind.kind}`));

	// A changed map context does not show the previous context's graph while its own loads.
	let settledMapContext: string | null = null;
	const topology = createQuery<ResourceTopology>(() => {
		const context = mapContext;
		return {
			...mapSpecs.topology,
			placeholderData: (previous: ResourceTopology | undefined) => (settledMapContext === context ? previous : undefined),
		};
	});
	$effect(() => {
		if (topology.isSuccess && !topology.isPlaceholderData) settledMapContext = mapContext;
	});

	let metricsReady = $state(false);
	let metricsScopeKey = "";
	$effect(() => {
		const key = JSON.stringify(specs.map(({ specs: spec }) => spec.metrics.queryKey));
		if (metricsScopeKey === key) return;
		metricsScopeKey = key;
		metricsReady = false;
	});
	$effect(() => {
		const rows = scope.data?.resources.length ?? 0;
		const mapOpen = current.mapPanelOpen;
		if (metricsReady || contexts.length === 0 || !scope.isSuccess || scope.isPlaceholderData
			|| (mapOpen && topology.isPending) || !globalThis.window) return;
		diagnosticLog("resources.metrics.defer", { ms: BACKGROUND_METRICS_DELAY_MS, rows, mapOpen });
		const timer = window.setTimeout(() => {
			diagnosticLog("resources.metrics.enable", { rows, mapOpen });
			metricsReady = true;
		}, BACKGROUND_METRICS_DELAY_MS);
		return () => window.clearTimeout(timer);
	});
	const metricsQueries = createQueries(() => ({
		queries: specs.map(({ specs: spec }) => ({ ...spec.metrics, enabled: metricsReady && current.fetchKeys.length > 0 })),
	}));
	const metricsIndex = $derived(resourceMetricIndex(metricsQueries.map((query, index) => ({
		clusterContext: specs[index]?.clusterContext ?? "",
		summary: query.data,
	}))));
	// Like the native client, the card shows its loading state until every context's read settles,
	// so one settled context never stands in for the whole workspace.
	const metricsCardState = $derived.by(() => {
		// Results kept from an earlier scope say nothing about a view that reads nothing.
		if (!current.fetchKeys.length) return { message: "metrics not read", contexts: [] };
		const reads: ContextMetricsRead[] = [];
		for (const [index, query] of metricsQueries.entries()) {
			const clusterContext = specs[index]?.clusterContext ?? "";
			if (query.isError) {
				const forbidden = isAppError(query.error) && query.error.kind === "forbidden";
				reads.push({ clusterContext, failure: forbidden ? "forbidden" : "unavailable" });
			} else if (query.data) {
				reads.push({ clusterContext, summary: query.data });
			} else {
				return metricsCard([]);
			}
		}
		return metricsCard(reads);
	});

	const live = liveViewRefresh(client, () => specs.flatMap(({ clusterContext, specs: spec, fetchKeys }) => {
		const view = resourceBrowserLiveView(
			{ workspaceId: current.readContext.workspaceId, clusterContext, kubeconfigSourceKey, sourceReady },
			spec,
			{
				fetchKeys,
				namespaces: current.namespaces,
				mapPanelOpen: current.mapPanelOpen && clusterContext === mapContext,
				focusedApplication: clusterContext === primary ? current.focusedApplication : null,
				shownVersions: scope.versions.get(clusterContext) ?? null,
			},
		);
		return view ? [view] : [];
	}));

	// A context without shown rows has no table evidence to call stale.
	const shown = $derived(live.stateOf(scope.shownContexts));
	const rowRefreshPending = $derived(specs.map(({ specs: spec }) => readRefreshPending(queryCache.find({
		queryKey: spec.resources.queryKey,
		exact: true,
	}))));
	const shownRowsPending = $derived(scopeQueries.some((query, index) =>
		scope.shownContexts.includes(contexts[index]) && (rowRefreshPending[index] || query.fetchStatus !== "idle")));
	const failedTableRead = $derived(scopeQueries.findIndex((query, index) =>
		query.isError && scope.shownContexts.includes(contexts[index])));
	const tableError = $derived(scopeQueries[failedTableRead]?.error ?? shown.reloadError);
	const tableCurrent = $derived(shown.status === "connected" && !shown.catchingUp && !tableError
		&& !shownRowsPending && !scope.isError && !scope.isPlaceholderData);
	// Map membership uses rows from this context, even when the table is collapsed.
	const map = $derived(live.stateOf([mapContext]));
	const mapShown = $derived(current.mapPanelOpen && Boolean(topology.data));
	const mapRead = $derived(contexts.indexOf(mapContext));
	const mapRows = $derived(scopeQueries[mapRead]);
	const topologyRefreshPending = $derived(readRefreshPending(queryCache.find({
		queryKey: mapSpecs.topology.queryKey,
		exact: true,
	})));
	// Catch-up can be clearing caches before the topology query starts.
	const mapCurrent = $derived(mapShown && !topologyRefreshPending && !topology.isError && !topology.isPlaceholderData && topology.fetchStatus === "idle"
		&& map.status === "connected" && !map.catchingUp && !map.reloadError
		&& !rowRefreshPending[mapRead] && !mapRows?.isError && !mapRows?.isPlaceholderData && mapRows?.fetchStatus === "idle");
	const tableShown = $derived(current.tablePanelOpen && Boolean(scope.data));
	const mapError = $derived(mapRows?.error ?? map.reloadError);
	const tableExplainsMapError = $derived(tableShown && (
		(failedTableRead >= 0 && failedTableRead === mapRead)
		|| (failedTableRead < 0 && !mapRows?.error && Boolean(shown.reloadError) && shown.reloadContext === mapContext)
	));
	const notice = $derived({
		table: tableShown ? {
			status: shown.status,
			current: tableCurrent,
			error: tableError,
			context: contexts.length > 1 ? contexts[failedTableRead] : undefined,
		} : null,
		map: mapShown ? {
			status: map.status,
			current: mapCurrent,
			failed: topology.isError,
			error: !topology.isError && !tableExplainsMapError ? mapError : null,
			sharesTableError: tableExplainsMapError,
		} : null,
	});
	const freshness = {
		get tableCurrent() { return tableCurrent; },
		get mapCurrent() { return mapCurrent; },
		get notice() { return notice; },
	};

	return {
		/** Read contexts in workspace rank order. */
		get contexts() { return contexts; },
		get mapContext() { return mapContext; },
		selectMapContext(clusterContext: string) { chosenMapContext = clusterContext; },
		get scope() { return scope; },
		get rowReads() { return rowReads; },
		get namespaces() { return namespaces; },
		get namespacesReady() { return namespaceQueries.length > 0 && namespaceQueries.every((query) => query.isSuccess); },
		/** Each context's namespace names, or null where the list was not read. */
		get namespaceNames() { return namespaceNames; },
		get kinds() { return kinds; },
		get kindsReady() { return kindQueries.length > 0 && kindQueries.every((query) => query.isSuccess); },
		get topology() { return topology; },
		get topologyFitViewKey() { return mapSpecs.topologyFitViewKey; },
		get metricsIndex() { return metricsIndex; },
		get metricsCard() { return metricsCardState; },
		get freshness() { return freshness; },
		live,
	};
}

/** Items of every list in order, keeping the first of each identity. */
function unionBy<T>(lists: readonly (readonly T[])[], identity: (item: T) => string): T[] {
	if (lists.length === 1) return [...lists[0]];
	const seen = new Map<string, T>();
	for (const list of lists) for (const item of list) if (!seen.has(identity(item))) seen.set(identity(item), item);
	return [...seen.values()];
}
