<script module lang="ts">
	const loadYamlPane = () => import("./ResourceYamlPane.svelte");
	const loadArgoPane = () => import("@/features/gitops/ArgoApplicationDetails.svelte");
	let execTabImport: Promise<typeof import("./ExecTab.svelte")> | undefined;

	function loadExecTab() {
		return (execTabImport ??= import("./ExecTab.svelte"));
	}

	function retryExecTabLoad() {
		execTabImport = undefined;
		return loadExecTab();
	}
</script>

<script lang="ts">
	import { createQuery, useQueryClient } from "@tanstack/svelte-query";
	import { onDestroy, untrack } from "svelte";
	import { ChevronLeft, ChevronRight } from "lucide-svelte";
	import { SvelteSet } from "svelte/reactivity";
	import { Button, Spinner, Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/svelte";
	import { loadingDelay } from "@/lib/loading-delay.svelte";
	import {
		formatExactTimeOnly,
		formatExactTimestamp,
	} from "@/components/timestamp-format";
	import { messageFromError } from "@/lib/error-redaction";
	import { diagnosticLog } from "@/lib/diagnostics";
	import type { TauriClient } from "@/lib/tauri";
	import DeferredSurface from "@/components/DeferredSurface.svelte";
	import { resourceDetailWatches } from "./resourceDetailWatches.svelte";
	import type {
		ArgoApplicationSummary,
		ResourceDetailsFull,
		ResourceEventSummary,
		ResourceSummary,
		YamlEncoding,
		YamlViewMode,
	} from "@/lib/types";
	import { hasRollout, RolloutDiagnosis, useObservedHistory } from "@/features/rollout-diagnosis";
	import type { PathStateDetailTab, PathStateResourceDetailState } from "@/lib/path-state";
	import type { PaletteDetailTarget } from "@/features/command-palette/actions";
	import { argoApplicationReads } from "@/lib/argo-application-inspection";
	import { createReadRefresh } from "@/lib/live-view-refresh";
	import { queryKeys, queryMatchers } from "@/lib/queryKeys";
	import { RESOURCE_RECOVERY_INTERVAL } from "@/lib/resource-watch";
	import type { WorkspaceReadContext } from "@/lib/workspaceReadContext";
	import {
		getSettingsSnapshot,
		settingsStore,
	} from "@/lib/settings-store";
	import {
		buildIncidentSignals,
		getConditionRows,
		getContainerStatusRows,
	} from "./helpers";
	import {
		buildResourceDetailReadSpec,
		resourceDetailsQuery,
		resourceEventsQuery,
	} from "./resourceDetailReadSpec";
	import DeliveryTrace from "./DeliveryTrace.svelte";
	import DeliveryPointer from "./DeliveryPointer.svelte";
	import { deliveryTarget } from "./delivery-objects";
	import { fluxAutomationTarget } from "./flux-automation";
	import ResourceProfile from "./ResourceProfile.svelte";
	import { profileTarget } from "./resource-profile";
	import SourceConsumers from "./SourceConsumers.svelte";
	import { consumersTarget } from "./source-consumers";
	import ResourceCompare from "./ResourceCompare.svelte";
	import GatewayInspection from "./GatewayInspection.svelte";
	import { isGatewayResource } from "@/lib/gateway-inspection";
	import { isBuiltinKind } from "@/lib/kind-identity";
	import { hasStorageDiagnosis } from "@/lib/storage-diagnosis";
	import DetailsTab from "./DetailsTab.svelte";
	import StorageDiagnosis from "./StorageDiagnosis.svelte";
	import WorkloadDiagnosis from "./WorkloadDiagnosis.svelte";
	import { diagnosisApplies } from "./workload-diagnosis";
	import RequestPath from "./RequestPath.svelte";
	import { canFollowRequest } from "./request-path-model";
	import DeploymentRevisionsTab from "./DeploymentRevisionsTab.svelte";
	import EventsTab from "./EventsTab.svelte";
	import PortForwardTab from "./PortForwardTab.svelte";
	import ResourceActionsTab from "./ResourceActionsTab.svelte";
	import ResourceLogsPane from "./ResourceLogsPane.svelte";
	import { sortIncidentEvents } from "./incident-events";
	import {
		buildIncidentTimeline,
	} from "./incident-timeline";
	import type { ParsedLogLine } from "./log-helpers";
	import {
		buildCuratedMetadata,
		formatObjectRows,
		formatStatusRows,
		visibleMetadataBadges,
	} from "./metadata-details";

	type DetailTab =
		| "details"
		| "yaml"
		| "events"
		| "logs"
		| "exec"
		| "portForward"
		| "revisions"
		| "operations"
		| "argo";
	const DETAIL_TABS: DetailTab[] = [
		"details", "yaml", "events", "logs", "exec", "portForward", "revisions", "operations", "argo",
	];

	let {
		client,
		resource,
		compareRows,
		workspaceReadContext,
		argoApplicationSummary = null,
		onOpenHelmRelease,
		initialPathState = null,
		onPathStateChange = () => {},
		onPaletteTarget,
		onResourceInspect,
	}: {
		client: TauriClient;
		resource: ResourceSummary;
		compareRows: ResourceSummary[];
		workspaceReadContext: WorkspaceReadContext;
		argoApplicationSummary?: ArgoApplicationSummary | null;
		onOpenHelmRelease?: (releaseName: string, namespace: string | null, cluster: string) => void;
		initialPathState?: PathStateResourceDetailState | null;
		onPathStateChange?: (state: PathStateResourceDetailState) => void;
		onPaletteTarget?: (target: PaletteDetailTarget | null) => void;
		/** Opens another object in this panel. `container` picks whose logs the Logs tab opens on. */
		onResourceInspect: (resource: ResourceSummary, tab?: PathStateDetailTab, container?: string) => void;
	} = $props();

	const queryClient = useQueryClient();
	const kubeconfigSourceKey = $derived(workspaceReadContext.kubeconfigSourceKey);
	const timestampTimezone = $derived($settingsStore.timestampTimezone);
	function initialDetailSnapshot(): PathStateResourceDetailState | null {
		return initialPathState;
	}
	const initialDetailState = initialDetailSnapshot();
	let yamlViewMode = $state<YamlViewMode>(
		initialDetailState?.yamlViewMode ?? getSettingsSnapshot().yamlViewModeDefault,
	);
	let yamlEncoding = $state<YamlEncoding>(
		initialDetailState?.yamlEncoding ?? getSettingsSnapshot().yamlEncodingDefault,
	);
	let activeTab = $state<DetailTab>(initialDetailState?.activeTab ?? "details");
	let appliedInitialActiveTab = $state<DetailTab | null>(initialDetailState?.activeTab ?? null);
	let metadataLabelsExpanded = $state(initialDetailState?.metadataLabelsExpanded ?? false);
	let metadataAnnotationsExpanded = $state(
		initialDetailState?.metadataAnnotationsExpanded ?? false,
	);
	let selectedContainer = $state(initialDetailState?.selectedContainer ?? "");
	let logFilter = $state(initialDetailState?.logFilter ?? "");
	let logWrapLines = $state(initialDetailState?.logWrapLines ?? true);
	let logLatestFirst = $state(initialDetailState?.logLatestFirst ?? false);
	let parsedLogLines = $state.raw<ParsedLogLine[]>([]);
	const visitedTabs = new SvelteSet<DetailTab>();
	$effect(() => {
		visitedTabs.add(activeTab);
	});
	const showEventsWarnings = $derived(
		activeTab === "details" || activeTab === "events",
	);
	let yamlShowFullDiff = $state(initialDetailState?.yamlShowFullDiff ?? false);
	let resourceRefreshVersion = $state(0);
	let ExecTabComponent = $state<typeof import("./ExecTab.svelte").default | null>(null);
	let execTabLoadError = $state<unknown>(null);
	const execModuleLoading = loadingDelay(() => activeTab === "exec" && !ExecTabComponent && !execTabLoadError);

	const readSpec = $derived(
		buildResourceDetailReadSpec(resource, kubeconfigSourceKey, yamlViewMode, yamlEncoding),
	);
	const resourceKey = $derived(readSpec.identity.key);
	const dynamicKind = $derived(readSpec.dynamicKind);
	const detailReadPermission = $derived(readSpec.detailReadPermission);
	const detailsEnabled = $derived(readSpec.detailsEnabled);
	const eventsEnabled = $derived(readSpec.eventsEnabled);
	const isPod = $derived(resource.kind === "Pod" && Boolean(resource.namespace));
	const isStatefulSet = $derived(
		resource.kind === "StatefulSet" && !resource.dynamic &&
		(!resource.apiVersion || resource.apiVersion === "apps/v1"),
	);
	const canShowLogs = $derived(
		Boolean(resource.namespace) &&
			(isStatefulSet || resource.kind === "Pod" || resource.kind === "Deployment" || resource.kind === "Service"),
	);
	const canShowExec = $derived(isPod);
	const canShowRevisions = $derived((isStatefulSet || resource.kind === "Deployment") && Boolean(resource.namespace));
	const canShowPortForward = $derived(
		(resource.kind === "Pod" || resource.kind === "Service") && Boolean(resource.namespace),
	);
	const isArgoApplication = $derived(
		resource.kind === "Application" && resource.group === "argoproj.io",
	);
	const argoApplicationReadsMatch = $derived(
		isArgoApplication ? argoApplicationReads({ ...workspaceReadContext, clusterContext: resource.cluster }, resource) : null,
	);

	$effect(() => {
		if (activeTab !== "exec" || ExecTabComponent || execTabLoadError) return;
		void loadExecTab()
			.then((module) => {
				ExecTabComponent = module.default;
			})
			.catch((cause: unknown) => {
				execTabLoadError = cause;
			});
	});

	function retryExecTab() {
		execTabLoadError = null;
		void retryExecTabLoad()
			.then((module) => {
				ExecTabComponent = module.default;
			})
			.catch((cause: unknown) => {
				execTabLoadError = cause;
			});
	}
	const history = useObservedHistory();
	const watches = resourceDetailWatches(
		() => client,
		queryClient,
		() => detailsEnabled ? {
			resource, watchKey: readSpec.resourceWatchKey, detailsQueryKey: readSpec.detailsQueryKey,
			relatedQueryKeys: [
				queryKeys.deliveryTraceScope(resource, kubeconfigSourceKey),
				queryKeys.resourceProfileScope(resource, kubeconfigSourceKey),
			],
			argoReads: argoApplicationReadsMatch, source: kubeconfigSourceKey,
		} : null,
		() => eventsEnabled ? {
			key: resourceKey, source: kubeconfigSourceKey, read: untrack(() => readSpec),
		} : null,
		() => { if (activeTab === "yaml") resourceRefreshVersion += 1; },
		{
			queryKey: () => hasRollout(resource) ? queryKeys.rolloutDiagnosis(resource, kubeconfigSourceKey) : null,
			onWatch: (watched, state, message) => history?.watch(watched, state, Date.now(), message),
		},
	);

	$effect(() => {
		const key = resourceKey;
		diagnosticLog("detail.mount", { key });
		return () => diagnosticLog("detail.unmount", { key });
	});

	const detailsQuery = createQuery<ResourceDetailsFull>(() =>
		resourceDetailsQuery(client, readSpec, detailsEnabled),
	);
	const forwardPod = $derived(activeTab === "portForward" && isPod && !resource.dynamic && detailsEnabled);
	$effect(() => {
		if (!forwardPod) return;
		// A missed watch update can leave finished init containers in the cached ports.
		// Only entering Forward triggers this read. An initial load already covers it.
		untrack(() => {
			if (!detailsQuery.isFetching && (detailsQuery.data || detailsQuery.isError)) void detailsQuery.refetch();
		});
	});
	// The rollout is also read on a timer and by its button, so the summary and delivery beside it can be older.
	// A read of them that already runs can be too, so another one follows it.
	const detailsRefresh = createReadRefresh(queryClient, () => {
		const details = queryMatchers.exact(readSpec.detailsQueryKey);
		const delivery = queryMatchers.prefix(queryKeys.deliveryTraceScope(resource, kubeconfigSourceKey));
		return { match: (query) => details(query) || delivery(query) };
	});
	onDestroy(detailsRefresh.dispose);
	const eventsUid = $derived.by(() => {
		const uid = detailsQuery.data?.metadata?.uid;
		return String(uid) === uid ? uid : undefined;
	});
	const liveUid = $derived(detailsQuery.data?.summary.uid ?? eventsUid);
	const openedUid = $derived(resource.uid);
	const openedAt = $derived.by(() => (openedUid && resourceKey ? Date.now() : 0));
	const otherUid = $derived(openedUid && liveUid && liveUid !== openedUid ? liveUid : null);
	// The details are cached by name, so they can still be those of the object this one replaced.
	const cachedOtherUid = $derived(otherUid !== null && detailsQuery.dataUpdatedAt < openedAt);
	$effect(() => {
		if (cachedOtherUid) untrack(() => void detailsQuery.refetch({ cancelRefetch: false }));
	});
	const replacedBy = $derived(cachedOtherUid ? null : otherUid);
	// Read by the opened UID, or by the details read's when the opened row has none.
	const identityReady = $derived(Boolean(resource.uid) || detailsQuery.isSuccess || detailsQuery.isError);
	const deliveryTraceTarget = $derived(identityReady ? deliveryTarget(resource, resource.uid ?? liveUid) : null);
	const resourceProfileTarget = $derived(identityReady ? profileTarget(resource, resource.uid ?? liveUid) : null);
	const sourceConsumersTarget = $derived(identityReady ? consumersTarget(resource, resource.uid ?? liveUid) : null);
	// The query key names the Pod. A recreated Pod can have the same name.
	const forwardIdentityMatches = $derived.by(() => {
		const data = detailsQuery.data;
		if (!forwardPod || !data || !resource.uid) return false;
		const uid = data.summary.uid ?? eventsUid;
		return uid === resource.uid && (eventsUid === undefined || eventsUid === uid);
	});
	// Events are matched by UID, so wait for the details read that supplies it.
	const eventsReady = $derived(
		!detailsEnabled || detailsQuery.isSuccess || detailsQuery.isError,
	);
	const eventsQuery = createQuery<ResourceEventSummary[]>(() => ({
		...resourceEventsQuery(client, readSpec, eventsUid, eventsEnabled && eventsReady, queryClient),
		refetchInterval: !watches.eventsConnected
			? (query) => query.state.status === "success" ? RESOURCE_RECOVERY_INTERVAL : false
			: false,
	}));

	const detailResource = $derived(detailsQuery.data?.summary ?? resource);
	const automationTarget = $derived(fluxAutomationTarget(detailResource, resource.uid ?? liveUid));
	let actionFilterRequest = $state.raw<{ filter: "restart" | "scale" }>();
	$effect(() => {
		if (!onPaletteTarget) return;
		const register = onPaletteTarget;
		register({
			resource,
			canShowLogs,
			open(command) {
				if (command !== "logs") actionFilterRequest = { filter: command };
				tabChanged(command === "logs" ? "logs" : "operations");
			},
		});
		return () => register(null);
	});
	const conditionRows = $derived(getConditionRows(detailsQuery.data?.status));
	const containerRows = $derived(getContainerStatusRows(detailsQuery.data?.status, detailResource.kind));
	const containerOptions = $derived.by(() => {
		// An init container is an option only when its logs were asked for.
		const requested = initialDetailState?.selectedContainer;
		const regularContainers = containerRows.filter((container) => container.type !== "init" || container.name === requested);
		return (regularContainers.length > 0 ? regularContainers : containerRows).map(
			(container) => container.name,
		);
	});
	const metadataRows = $derived(formatObjectRows(detailsQuery.data?.metadata ?? {}));
	const curatedMetadata = $derived(
		buildCuratedMetadata(detailsQuery.data?.metadata ?? {}, detailResource),
	);
	const visibleMetadataLabels = $derived(
		visibleMetadataBadges(curatedMetadata.labels, metadataLabelsExpanded),
	);
	const visibleMetadataAnnotations = $derived(
		visibleMetadataBadges(curatedMetadata.annotations, metadataAnnotationsExpanded),
	);
	const statusDetails = $derived(formatStatusRows(
		detailsQuery.data?.status ?? {},
		detailResource.kind === "Pod" && !detailResource.dynamic,
	));
	const resourceYaml = $derived(detailsQuery.data?.yaml ?? "");
	const sortedEvents = $derived(sortIncidentEvents(eventsQuery.data ?? []));
	const signalContainers = $derived(
		detailResource.kind === "Pod" &&
			(detailsQuery.data || (detailsQuery.isPending && !detailsQuery.isError))
			? containerRows
			: undefined,
	);
	const incidentSignals = $derived(
		buildIncidentSignals(
			detailResource,
			conditionRows,
			sortedEvents,
			signalContainers,
		),
	);
	const topIncidentSignals = $derived(incidentSignals.slice(0, 3));
	const incidentTimeline = $derived(
		activeTab === "details" ? buildIncidentTimeline({
			resource: detailResource,
			conditions: conditionRows,
			events: sortedEvents,
			containers: signalContainers,
			logLines: parsedLogLines,
		}) : [],
	);

	$effect(() => {
		const requestedTab = initialPathState?.activeTab ?? null;
		if (!requestedTab || requestedTab === appliedInitialActiveTab) return;
		appliedInitialActiveTab = requestedTab;
		if (isDetailTabAvailable(requestedTab)) {
			activeTab = requestedTab;
		}
	});

	$effect(() => {
		if (!isDetailTabAvailable(activeTab)) {
			activeTab = "details";
		}
	});

	$effect(() => {
		onPathStateChange({
			activeTab,
			metadataLabelsExpanded,
			metadataAnnotationsExpanded,
			selectedContainer,
			logFilter,
			logWrapLines,
			logLatestFirst,
			yamlViewMode,
			yamlEncoding,
			yamlShowFullDiff,
		});
	});

	function formatLogTime(timestamp: string | undefined): string {
		return formatExactTimeOnly(timestamp, timestampTimezone) ?? "-";
	}

	function formatFullTimestamp(timestamp: string | null | undefined): string {
		return formatExactTimestamp(timestamp, timestampTimezone, "millisecond") ?? timestamp ?? "-";
	}

	function formatEventExactTime(event: ResourceEventSummary): string {
		return formatExactTimestamp(event.lastSeenAt, timestampTimezone, "millisecond") ?? event.lastSeen;
	}

	function formatEventCompactTime(event: ResourceEventSummary): string {
		return formatExactTimeOnly(event.lastSeenAt, timestampTimezone, "second") ?? event.lastSeen;
	}

	function tabChanged(value: string) {
		const nextTab = DETAIL_TABS.find((tab) => tab === value);
		if (!nextTab) return;
		if (isDetailTabAvailable(nextTab)) {
			diagnosticLog("detail.tab.click", { key: resourceKey, tab: nextTab });
			activeTab = nextTab;
		}
	}

	function isDetailTabAvailable(tab: DetailTab): boolean {
		if (tab === "logs") return canShowLogs;
		if (tab === "exec") return canShowExec;
		if (tab === "portForward") return canShowPortForward;
		if (tab === "revisions") return canShowRevisions;
		if (tab === "operations") return true;
		if (tab === "argo") return isArgoApplication;
		return true;
	}
	let panelScroll: HTMLDivElement;
	$effect(() => {
		if (activeTab) panelScroll.scrollTop = 0;
	});

	let tabRail: HTMLDivElement;
	let railWidth = $state(0);
	let tabsWidth = $state(0);
	let viewportWidth = $state(0);
	let railOffset = $state(0);
	const overflow = $derived(tabsWidth > railWidth);
	const atStart = $derived(railOffset <= 0);
	const atEnd = $derived(railOffset + viewportWidth >= tabsWidth - 1);
	function scrollTabs(direction: -1 | 1) {
		if (direction < 0 ? atStart : atEnd) return;
		tabRail.scrollBy({ left: direction * Math.max(80, railWidth - 120) });
	}
	$effect(() => {
		if (!activeTab || !viewportWidth || !tabsWidth) return;
		const selected = tabRail.querySelector<HTMLElement>('[role="tab"][aria-selected="true"]');
		if (!selected) return;
		const rail = tabRail.getBoundingClientRect();
		const tab = selected.getBoundingClientRect();
		if (tab.left < rail.left) tabRail.scrollLeft += tab.left - rail.left;
		else if (tab.right > rail.right) tabRail.scrollLeft += tab.right - rail.right;
	});
</script>

<Tabs value={activeTab} onValueChange={tabChanged} class="h-full min-h-0 gap-3">
	<div class="flex min-w-0 shrink-0 items-center" bind:clientWidth={railWidth}>
		{#if overflow}
			<Button size="icon-sm" variant="ghost" aria-label="Scroll tabs left"
				aria-disabled={atStart} onclick={() => scrollTabs(-1)}><ChevronLeft /></Button>
		{/if}
		<div class="min-w-0 flex-1 overflow-x-auto overflow-y-hidden pb-1" bind:this={tabRail} bind:clientWidth={viewportWidth}
			onscroll={() => (railOffset = tabRail.scrollLeft)}>
			<div class="w-max" bind:clientWidth={tabsWidth}>
				<TabsList variant="line" class="justify-start">
					<TabsTrigger value="details">Details</TabsTrigger>
					<TabsTrigger value="events">Events</TabsTrigger>
					{#if canShowLogs}<TabsTrigger value="logs">Logs</TabsTrigger>{/if}
					{#if canShowExec}<TabsTrigger value="exec">Exec</TabsTrigger>{/if}
					{#if canShowPortForward}<TabsTrigger value="portForward">Forward</TabsTrigger>{/if}
					{#if canShowRevisions}<TabsTrigger value="revisions">Revisions</TabsTrigger>{/if}
					{#if isArgoApplication}<TabsTrigger value="argo">Argo CD</TabsTrigger>{/if}
					<TabsTrigger value="operations">Actions</TabsTrigger>
					<TabsTrigger value="yaml">YAML</TabsTrigger>
				</TabsList>
			</div>
		</div>
		{#if overflow}
			<Button size="icon-sm" variant="ghost" aria-label="Scroll tabs right"
				aria-disabled={atEnd} onclick={() => scrollTabs(1)}><ChevronRight /></Button>
		{/if}
	</div>
	<div bind:this={panelScroll} class="flex min-h-0 flex-1 flex-col gap-3 overflow-y-auto overscroll-contain">
		{@render panels()}
	</div>
</Tabs>

{#snippet panels()}

	{#if watches.resourceError}
		<p class="text-muted-foreground text-xs">
			Realtime watch failed: {watches.resourceError}. Showing the last loaded data.
		</p>
	{/if}
	{#if showEventsWarnings && watches.eventsError}
		<p class="text-muted-foreground text-xs">
			Events watch failed: {watches.eventsError}
		</p>
	{/if}
	{#if showEventsWarnings && eventsQuery.isRefetchError}
		<p class="text-muted-foreground text-xs">
			Events refresh failed: {messageFromError(eventsQuery.error)}
		</p>
	{/if}

	{#if isArgoApplication && (activeTab === "argo" || activeTab === "details") && deliveryTraceTarget && workspaceReadContext.sourceReady}
		<DeliveryPointer {client} {resource} target={deliveryTraceTarget} {kubeconfigSourceKey} replaced={replacedBy !== null} onInspect={onResourceInspect}
			shown={activeTab === "argo"} onShowDelivery={() => tabChanged("details")} />
	{/if}

	{#if visitedTabs.has("details")}<DetailsTab
		{client}
		{kubeconfigSourceKey}
		{resourceKey}
		{detailsQuery}
		{eventsQuery}
		{detailResource}
		{automationTarget}
		{conditionRows}
		{containerRows}
		{metadataRows}
		{statusDetails}
		{curatedMetadata}
		{visibleMetadataLabels}
		{visibleMetadataAnnotations}
		{topIncidentSignals}
		{incidentTimeline}
		{onOpenHelmRelease}
		requiredPermission={detailReadPermission}
		bind:metadataLabelsExpanded
		bind:metadataAnnotationsExpanded
		{formatFullTimestamp}
	>
		{#if replacedBy}
			<p role="status" class="mb-3 break-all rounded-md border border-amber-500/35 bg-amber-500/5 p-3 text-xs">
				A different object now has this name. Opened UID {resource.uid}, live UID {replacedBy}.
			</p>
		{/if}
		{#if activeTab === "details" && deliveryTraceTarget && workspaceReadContext.sourceReady}
			<DeliveryTrace {client} {resource} target={deliveryTraceTarget} {kubeconfigSourceKey} replaced={replacedBy !== null} onInspect={onResourceInspect} />
		{/if}
		{#if activeTab === "details" && sourceConsumersTarget && workspaceReadContext.sourceReady}
			<SourceConsumers {client} {resource} target={sourceConsumersTarget} workspace={workspaceReadContext} onInspect={onResourceInspect} />
		{/if}
		{#if activeTab === "details" && resourceProfileTarget && workspaceReadContext.sourceReady}
			<ResourceProfile {client} {resource} target={resourceProfileTarget} {kubeconfigSourceKey} onInspect={onResourceInspect} />
		{/if}
		{#if activeTab === "details" && !resource.dynamic && isBuiltinKind(resource.kind) && resource.kind !== "Secret" && workspaceReadContext.sourceReady}
			{#key JSON.stringify([workspaceReadContext.workspaceId, resourceKey, resource.uid, detailResource.uid, kubeconfigSourceKey])}
				<ResourceCompare {client} resource={resource.uid ? resource : detailResource} candidates={compareRows} {kubeconfigSourceKey} onInspect={onResourceInspect} />
			{/key}
		{/if}
		{#if activeTab === "details" && hasRollout(resource) && workspaceReadContext.sourceReady}
			<RolloutDiagnosis {client} {resource} {kubeconfigSourceKey} onInspect={onResourceInspect} record onObservedChange={detailsRefresh.notify} />
		{/if}
		{#snippet storage()}
			{#if detailsQuery.data && hasStorageDiagnosis(detailResource) && workspaceReadContext.sourceReady}
				{@const uid = eventsUid ?? detailResource.uid ?? undefined}
				{#key JSON.stringify([resourceKey, uid, kubeconfigSourceKey])}
					<StorageDiagnosis {client} resource={detailResource} {uid} {kubeconfigSourceKey} {formatFullTimestamp} {onResourceInspect} />
				{/key}
			{/if}
		{/snippet}
		{#snippet diagnosis()}
			{#if activeTab === "details" && workspaceReadContext.sourceReady && diagnosisApplies(detailResource, detailsQuery.data?.status, Boolean(detailsQuery.data?.metadata?.deletionTimestamp))}
				<WorkloadDiagnosis {client} resource={detailResource} uid={detailResource.uid ?? eventsUid} {kubeconfigSourceKey} formatTime={formatFullTimestamp} onInspect={(target, container) => onResourceInspect(target, container ? "logs" : undefined, container)} />
			{/if}
		{/snippet}
		{#if activeTab === "details" && isGatewayResource(resource) && detailsQuery.data && workspaceReadContext.sourceReady}
			<GatewayInspection
				{client}
				{resource}
				uid={detailResource.uid}
				resourceVersion={String(detailsQuery.data.metadata?.resourceVersion ?? "")}
				{kubeconfigSourceKey}
				{formatFullTimestamp}
				onInspect={onResourceInspect}
			/>
		{/if}
		{#snippet requestPath()}
			{#if canFollowRequest(resource) && workspaceReadContext.sourceReady}
				<RequestPath {client} {resource} {kubeconfigSourceKey} active={activeTab === "details"} {formatFullTimestamp} onOpenResource={onResourceInspect} />
			{/if}
		{/snippet}
	</DetailsTab>{/if}

	{#if visitedTabs.has("yaml")}
		<TabsContent value="yaml" class="flex min-h-0 flex-col">
		<DeferredSurface load={loadYamlPane} label="YAML" showStatus={activeTab === "yaml"}>
			{#snippet children(ResourceYamlPane)}
				<ResourceYamlPane
					{client}
					{resource}
					{dynamicKind}
					{kubeconfigSourceKey}
					detailsYaml={resourceYaml}
					{detailsEnabled}
					active={activeTab === "yaml"}
					refreshVersion={resourceRefreshVersion}
					bind:yamlViewMode
					bind:yamlEncoding
					bind:yamlShowFullDiff
				/>
			{/snippet}
		</DeferredSurface>
		</TabsContent>
	{/if}

	{#if visitedTabs.has("events")}<EventsTab
		{eventsQuery}
		{sortedEvents}
		{formatEventExactTime}
		{formatEventCompactTime}
	/>{/if}

	{#if canShowLogs && visitedTabs.has("logs")}
		<ResourceLogsPane
			{client}
			{resource}
			{kubeconfigSourceKey}
			{isPod}
			{containerOptions}
			active={activeTab === "logs"}
			bind:selectedContainer
			bind:logFilter
			bind:logWrapLines
			bind:logLatestFirst
			bind:parsedLogLines
			{formatFullTimestamp}
			{formatLogTime}
		/>
	{/if}

	{#if canShowExec}<TabsContent value="exec" class="flex min-h-0 flex-col">
		{#if ExecTabComponent && !execModuleLoading.active}
			<ExecTabComponent
				{client}
				{resource}
				containers={containerRows}
				{selectedContainer}
				{kubeconfigSourceKey}
				active={activeTab === "exec"}
				onShow={() => (activeTab = "exec")}
			/>
		{:else if activeTab === "exec" && execTabLoadError}
			<div class="flex min-h-32 items-center justify-center gap-2 text-muted-foreground">
				<span>Failed to load Exec.</span>
				<Button type="button" variant="outline" size="sm" onclick={retryExecTab}>Retry</Button>
			</div>
		{:else if activeTab === "exec" && execModuleLoading.shown}
			<div class="flex min-h-32 items-center justify-center gap-2 text-muted-foreground">
				<Spinner />
				<span>Loading Exec</span>
			</div>
		{/if}
	</TabsContent>{/if}

	{#if canShowPortForward && visitedTabs.has("portForward")}<TabsContent value="portForward">
		{#if forwardPod && !detailsQuery.isFetching && (detailsQuery.isError || detailsQuery.isPaused || (detailsQuery.data && !forwardIdentityMatches))}
			<p class="text-muted-foreground text-xs">Pod port suggestions unavailable. Enter a port manually.</p>
		{/if}
		<PortForwardTab
			{client}
			{resource}
			{kubeconfigSourceKey}
			containerPorts={forwardIdentityMatches && !detailsQuery.isPaused ? detailsQuery.data?.containerPorts : undefined}
			portsAvailable={detailsQuery.isSuccess}
			serviceLoading={resource.kind === "Service" && detailsEnabled && detailsQuery.isFetching}
			portsLoading={forwardPod && detailsQuery.isFetching}
			yaml={resourceYaml}
			active={activeTab === "portForward"}
		/>
	</TabsContent>{/if}
	{#if canShowRevisions && visitedTabs.has("revisions")}
		<DeploymentRevisionsTab
			{client}
			{resource}
			{kubeconfigSourceKey}
			active={activeTab === "revisions"}
		/>
	{/if}
	{#if isArgoApplication && visitedTabs.has("argo")}
		<TabsContent value="argo" class="min-h-0">
			<DeferredSurface load={loadArgoPane} label="Argo CD">
				{#snippet children(ArgoApplicationDetails)}
					<ArgoApplicationDetails
							resourceSummary={resource}
							applicationSummary={argoApplicationSummary}
							applicationDetails={detailsQuery.data ?? null}
							{workspaceReadContext}
							active={activeTab === "argo"}
						/>
				{/snippet}
			</DeferredSurface>
		</TabsContent>
	{/if}
	<TabsContent value="operations">
		{#if visitedTabs.has("operations")}<ResourceActionsTab {client} resource={detailResource} {kubeconfigSourceKey} {actionFilterRequest} />{/if}
	</TabsContent>
{/snippet}
