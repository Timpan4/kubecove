<script lang="ts">
	import { setContext } from "svelte";
	import { prefersReducedMotion } from "svelte/motion";
	import { RESOURCE_ACTIVITY_CURRENT } from "./resource-activity-animation";
	import { ControlButton, Controls, SvelteFlow, type NodeTypes } from "@xyflow/svelte";
	import type { NodeEventWithPointer } from "@xyflow/svelte";
	import "@xyflow/svelte/dist/style.css";
	import { GitBranch, Network, PanelLeftClose } from "lucide-svelte";
	import FriendlyError from "@/components/FriendlyError.svelte";
	import {
		Badge,
		Button,
		Empty,
		EmptyDescription,
		EmptyHeader,
		EmptyTitle,
		Spinner,
	} from "@/components/ui/svelte";
	import { loadingDelay } from "@/lib/loading-delay.svelte";
	import type { ResourceSummary, ResourceTopology, TopologyMode } from "@/lib/types";
	import {
		type FlowTopologyNode,
	} from "./topology";
	import { buildFlowTopologyEdgeLayer, buildFlowTopologyPulses } from "./topology-edge-layer";
	import { buildTopologyGraph } from "./topology-graph";
	import { getFlowTopologyBounds, topologyTranslateExtentFromBounds } from "./topology-implementation";
	import { buildFlowTopologyLayoutStateFromGraph, selectFlowTopology, selectedStandaloneExpansionIdForGraph } from "./topology-view";
	import { TOPOLOGY_METRICS, type ResourceMetricIndex } from "@/lib/resource-metrics";
	import MapContextSelect from "./MapContextSelect.svelte";
	import MapGrid from "./MapGrid.svelte";
	import OwnershipSection from "./OwnershipSection.svelte";
	import MapConsumers from "./MapConsumers.svelte";
	import TopologyGroupList from "./TopologyGroupList.svelte";
	import type { MapGroups } from "./resourceBrowserGroups.svelte";
	import { sectionView } from "./topology-sections";
	import OwnershipMapEdgeLayer from "./OwnershipMapEdgeLayer.svelte";
	import OwnershipMapPulseLayer from "./OwnershipMapPulseLayer.svelte";
	import OwnershipMapViewport from "./OwnershipMapViewport.svelte";
	import OwnershipResourceNode from "./OwnershipResourceNode.svelte";
	import StandaloneKindGroupNode from "./StandaloneKindGroupNode.svelte";

	const nodeTypes: NodeTypes = {
		ownershipResource: OwnershipResourceNode,
		ownershipSection: OwnershipSection,
		standaloneKindGroup: StandaloneKindGroupNode,
	};
	// Keep small graphs mounted so Tab can reach offscreen nodes and pan them into view.
	const VISIBLE_ELEMENT_RENDER_THRESHOLD = 120;

	let {
		topology,
		metricsIndex,
		isLoading,
		isError,
		error,
		mode,
		selectedNodeId,
		showFullTopologyOnSelection = false,
		onFullMapChange,
		fitViewKey,
		onModeChange,
		onNodeSelect,
		onMapToggle,
		updatesCurrent = true,
		contexts = [],
		mapContext = "",
		onMapContextChange = () => {},
		groups,
	}: {
		topology: ResourceTopology | undefined;
		metricsIndex?: ResourceMetricIndex;
		isLoading: boolean;
		isError: boolean;
		error: unknown;
		mode: TopologyMode;
		selectedNodeId: string | null;
		showFullTopologyOnSelection?: boolean;
		onFullMapChange?: (full: boolean) => void;
		fitViewKey: string;
		onModeChange: (mode: TopologyMode) => void;
		onNodeSelect: (nodeId: string, resource: ResourceSummary | null) => void;
		onMapToggle?: () => void;
		updatesCurrent?: boolean;
		/** Workspace contexts in rank order; more than one shows the Map context select. */
		contexts?: readonly string[];
		mapContext?: string;
		onMapContextChange?: (context: string) => void;
		/** Groups by namespace and workload. While grouped, `topology` is the open branch only. */
		groups?: MapGroups;
	} = $props();
	setContext(RESOURCE_ACTIVITY_CURRENT, () => updatesCurrent);
	setContext(TOPOLOGY_METRICS, () => metricsIndex);
	const loading = loadingDelay(() => isLoading);

	let viewportWidth = $state(0);
	let viewportHeight = $state(0);
	let afterGraphElement = $state<HTMLDivElement>();
	let mapHeading = $state<HTMLDivElement>();
	let refreshErrorDetails = $state<HTMLDetailsElement>();
	let errorBranch: "graph" | "empty" | null = null;

	$effect.pre(() => {
		const next = error && topology && !loading.active && !isError
			? (topology.nodes.length && graph ? "graph" : "empty")
			: null;
		if (next !== errorBranch && refreshErrorDetails?.contains(document.activeElement)) {
			mapHeading?.focus();
		}
		errorBranch = next;
	});
	let expandedStandaloneKinds = $state<Set<string>>(new Set());
	// Collapsing a section only moves the visible rows. Reuse the indexed layout.
	let groupRevision = $state(0);
	let collapsedSections = $state<Set<string>>(new Set());
	const hasViewportSize = $derived(viewportWidth > 0 && viewportHeight > 0);
	const topologyGraph = $derived(topology ? buildTopologyGraph(topology) : null);
	let grid = $state(true);
	const selectedStandaloneExpansionId = $derived(
				topologyGraph ? selectedStandaloneExpansionIdForGraph(topologyGraph, selectedNodeId) : null,
	);
	const topologyLayoutState = $derived(
		topologyGraph
			? buildFlowTopologyLayoutStateFromGraph(
					topologyGraph,
					mode,
					expandedStandaloneKinds,
					selectedStandaloneExpansionId,
				)
			: null,
	);
	const selection = $derived(topologyLayoutState
		? selectFlowTopology(topologyLayoutState, { selectedNodeId, showFullTopologyOnSelection })
		: null);
	const graph = $derived(selection && topologyLayoutState && mode === "ownership"
		? sectionView(selection, topologyLayoutState.layout.sections ?? [], collapsedSections, !!selectedNodeId && !showFullTopologyOnSelection)
		: selection);
	const bounds = $derived(graph ? getFlowTopologyBounds(graph.nodes) : null);
	const translateExtent = $derived(topologyTranslateExtentFromBounds(
		bounds, { width: viewportWidth, height: viewportHeight },
	));
	const onlyRenderVisibleElements = $derived(
		graph
			? graph.nodes.length + graph.edges.length >= VISIBLE_ELEMENT_RENDER_THRESHOLD
			: false,
	);
	// Culled maps draw their edges in one SVG layer; see topology-edge-layer.ts.
	const edgeLayer = $derived(
		graph && onlyRenderVisibleElements
			? buildFlowTopologyEdgeLayer(graph.nodes, graph.edges)
			: null,
	);
	// Continuous edge motion repaints every frame: about a tenth of a core in WebKitGTK on a small
	// map. So it runs only on maps small enough to stay fully mounted, and only in the active window.
	let windowActive = $state(document.hasFocus());
	const edgeMotion = $derived(
		!onlyRenderVisibleElements && !prefersReducedMotion.current && windowActive,
	);
	// The pulse stops with the activity icons when live updates are not current.
	const pulses = $derived(
		graph && edgeMotion && updatesCurrent ? buildFlowTopologyPulses(graph.nodes, graph.edges) : [],
	);
	const focusedGraph = $derived(
		Boolean(
			selectedNodeId &&
				!showFullTopologyOnSelection &&
				graph &&
				topology &&
				(selection?.nodes.length ?? 0) < topology.nodes.length,
		),
	);
	const fitViewportKey = $derived(`${fitViewKey}:${viewportWidth}x${viewportHeight}`);
	const title = $derived(mode === "networkFlow" ? "Network Flow" : "Ownership Map");
	const errorTitle = $derived(
		mode === "networkFlow" ? "Failed to load network flow" : "Failed to load ownership map",
	);
	const emptyTitle = $derived(mode === "networkFlow" ? "No network flow" : "No ownership graph");
	const emptyDescription = $derived(
		mode === "networkFlow"
			? "No ingress, service, or pod traffic relationships were found in this scope."
			: "No workload ownership relationships were found in this scope.",
	);

	const handleNodeClick: NodeEventWithPointer<MouseEvent | TouchEvent, FlowTopologyNode> = ({
		node,
	}) => {
		if ((node.type === "ownershipSection" || node.id.startsWith("standalone-kind:")) && node.data.kind) {
			const section = node.type === "ownershipSection";
			const next = new Set(section ? collapsedSections : expandedStandaloneKinds);
			if (next.has(node.data.kind)) {
				next.delete(node.data.kind);
			} else {
				next.add(node.data.kind);
			}
			if (section) collapsedSections = next;
			else expandedStandaloneKinds = next;
			groupRevision++;
			return;
		}
		onNodeSelect(node.id, node.data.resource);
	};

</script>

<svelte:window onfocus={() => (windowActive = true)} onblur={() => (windowActive = false)} />

<div class="@container relative flex h-full min-h-0 min-w-0 flex-1 flex-col overflow-hidden rounded-lg border bg-surface-1 shadow-sm">
	<div class="flex flex-wrap items-center justify-between gap-2 border-b px-3 py-3">
		<div class="flex min-w-0 items-center gap-2">
			{#if onMapToggle}
				<Button
					type="button"
					variant="ghost"
					size="icon"
					class="size-7"
					onclick={onMapToggle}
					aria-label="Collapse ownership map"
					aria-pressed={true}
				>
					<PanelLeftClose />
				</Button>
			{/if}
			{#if mode === "networkFlow"}
				<Network class="hidden @min-[600px]:block" />
			{:else}
				<GitBranch class="hidden @min-[600px]:block" />
			{/if}
			<div class="min-w-0">
				<div class="truncate text-xs font-semibold" bind:this={mapHeading} tabindex="-1">{title}</div>
				<div class="text-[0.6875rem] text-muted-foreground">
					{#if focusedGraph}
						{selection?.nodes.length ?? 0} focused / {topology?.nodes.length ?? 0} nodes
						<span class="sr-only @min-[600px]:not-sr-only">/ {graph?.edges.length ?? 0} edges</span>
					{:else}
						{topology?.nodes.length ?? 0} nodes / {graph?.edges.length ?? 0} edges
					{/if}
				</div>
			</div>
		</div>
		<div class="flex flex-wrap items-center gap-2">
			{#if selectedNodeId && onFullMapChange}
				<Button
					type="button" size="sm" variant={showFullTopologyOnSelection ? "secondary" : "outline"}
					class="h-7 px-2 text-xs" aria-pressed={showFullTopologyOnSelection}
					aria-label="Keep full map visible during selection"
					title="Keep full map visible during selection"
					onclick={() => onFullMapChange?.(!showFullTopologyOnSelection)}
				>Full map</Button>
			{/if}
			{#if groups?.available && mode === "ownership"}
				<Button
					type="button" size="sm" variant={groups.grouped ? "secondary" : "outline"}
					class="h-7 px-2 text-xs" aria-pressed={groups.grouped}
					aria-label="Group by namespace and workload" title="Group by namespace and workload"
					onclick={() => groups.toggle()}
				>Group</Button>
			{/if}
			{#if contexts.length > 1}
				<MapContextSelect {contexts} value={mapContext} onChange={onMapContextChange} />
			{/if}
			<div class="inline-flex h-8 overflow-hidden rounded-md border bg-background p-0.5">
				<Button
					variant={mode === "ownership" ? "secondary" : "ghost"}
					size="sm"
					class="h-7 rounded-sm px-2 text-xs"
					onclick={() => onModeChange("ownership")}
					aria-pressed={mode === "ownership"}
				>
					<GitBranch data-icon="inline-start" />
					Ownership
				</Button>
				<Button
					variant={mode === "networkFlow" ? "secondary" : "ghost"}
					size="sm"
					class="h-7 rounded-sm px-2 text-xs"
					onclick={() => onModeChange("networkFlow")}
					aria-pressed={mode === "networkFlow"}
				>
					<Network data-icon="inline-start" />
					Network Flow
				</Button>
			</div>
			{#if topology?.warnings.length}
				<Badge variant="outline">{topology.warnings.length}</Badge>
			{/if}
		</div>
	</div>

	{#if groups?.groups && !loading.active && !isError}
		<TopologyGroupList map={groups} groups={groups.groups} />
	{/if}
	{#if loading.active}
		<div class="flex min-h-0 flex-1 items-center justify-center gap-2 text-xs text-muted-foreground">
			{#if loading.shown}
				<Spinner />
				<span>Loading topology</span>
			{/if}
		</div>
	{:else if isError}
		<div class="p-3">
			<FriendlyError
				{error}
				context={{ operation: "resourcesLoad", fallbackTitle: errorTitle }}
			/>
		</div>
	{:else if groups?.grouped && groups.branch === null}
		{#if error}<div class="relative h-12 shrink-0">{@render mapRefreshError()}</div>{/if}
	{:else if !topology || topology.nodes.length === 0 || !graph}
		<div class="relative flex min-h-0 flex-1">
			<Empty class="flex-1 border-0">
				<EmptyHeader>
					<EmptyTitle>{emptyTitle}</EmptyTitle>
					<EmptyDescription>{emptyDescription}</EmptyDescription>
				</EmptyHeader>
			</Empty>
			{#if topology && error}{@render mapRefreshError()}{/if}
		</div>
	{:else}
		<p class="sr-only focus-within:not-sr-only focus-within:border-b focus-within:px-3 focus-within:py-1.5 text-[0.6875rem] text-muted-foreground">
			Drag to pan. Scroll or use controls to zoom. Press Tab to reach graph nodes, or
			<Button
				variant="link"
				size="xs"
				class="h-auto px-0 align-baseline"
				onclick={() => afterGraphElement?.focus()}
			>skip graph</Button>.
		</p>
		<div
			class="relative min-h-0 flex-1"
			bind:clientWidth={viewportWidth}
			bind:clientHeight={viewportHeight}
		>
			{#if hasViewportSize}
				<SvelteFlow
					nodes={graph.nodes}
					edges={edgeLayer?.native ?? graph.edges}
					{nodeTypes}
					{translateExtent}
					class={edgeMotion ? "ownership-map-flow ownership-map-motion" : "ownership-map-flow"}
					minZoom={0.12}
					maxZoom={1.4}
					nodesDraggable={false}
					nodesConnectable={false}
					panOnDrag={true}
					panOnScroll={false}
					preventScrolling={true}
					edgesFocusable={false}
					zoomOnDoubleClick={false}
					zoomOnScroll={true}
					{onlyRenderVisibleElements}
					proOptions={{ hideAttribution: true }}
					onnodeclick={handleNodeClick}
				>
					<MapGrid {grid} nodes={graph.nodes} {viewportHeight} />
					{#if edgeLayer}
						<OwnershipMapEdgeLayer edges={edgeLayer.layered} />
					{/if}
					{#if pulses.length > 0}
						<OwnershipMapPulseLayer {pulses} />
					{/if}
					<OwnershipMapViewport
						nodes={graph.nodes}
						edges={graph.edges}
						{selectedNodeId}
						{viewportWidth}
						{viewportHeight}
						viewportKey={fitViewportKey}
						{groupRevision}
					/>
					<Controls title="Drag to pan. Scroll or use the controls to zoom." position="top-left" orientation="horizontal" showLock={false}>
						<ControlButton title="Show grid" aria-label="Show grid" aria-pressed={grid} onclick={() => grid = !grid}>
							<svg viewBox="0 0 24 24" aria-hidden="true" class={grid ? "" : "opacity-50"}>
								{#each [4, 12, 20] as x (x)}
									{#each [4, 12, 20] as y (y)}<circle cx={x} cy={y} r="2" />{/each}
								{/each}
							</svg>
						</ControlButton>
					</Controls>
				</SvelteFlow>
			{/if}
			<div class="absolute inset-x-0 bottom-0" bind:this={afterGraphElement} tabindex="-1"></div>
			{#if error}{@render mapRefreshError()}{/if}
		</div>
		{#if selectedNodeId && topologyGraph?.references?.consumers.has(selectedNodeId)}
			{#key selectedNodeId}
				<MapConsumers graph={topologyGraph} target={selectedNodeId} {onNodeSelect} />
			{/key}
		{/if}
		{#if topology.warnings.length > 0}
			<details class="shrink-0 border-t px-3 py-1 text-[0.6875rem] leading-4 text-muted-foreground">
				<summary class="cursor-pointer font-semibold text-foreground">Topology warnings ({topology.warnings.length})</summary>
				<div class="max-h-12 min-w-0 overflow-auto">
					{#each topology.warnings as warning}
						<div class="break-words">{warning}</div>
					{/each}
				</div>
			</details>
		{/if}
	{/if}
</div>

{#snippet mapRefreshError()}
	<details bind:this={refreshErrorDetails} data-map-refresh-error class="absolute right-3 bottom-3 z-20 max-h-[calc(100%_-_1.5rem)] max-w-[calc(100%_-_1.5rem)] overflow-auto rounded-md border bg-surface-1 px-3 py-2 text-xs text-muted-foreground shadow-lg">
		<summary class="cursor-pointer">Map refresh failed</summary>
		<FriendlyError {error} context={{ operation: "resourcesLoad", fallbackTitle: errorTitle }} scrollTechnicalDetail={false} />
	</details>
{/snippet}
