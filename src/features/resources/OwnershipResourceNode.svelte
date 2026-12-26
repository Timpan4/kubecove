<script lang="ts">
	import { getContext } from "svelte";
	import { CircleAlert, Pause } from "lucide-svelte";
	import { resourceLifecycle } from "./resource-lifecycle";
	import { RESOURCE_ACTIVITY_CURRENT } from "./resource-activity-animation";
	import ResourceActivityIcon from "./ResourceActivityIcon.svelte";
	import { Handle, Position, type NodeProps } from "@xyflow/svelte";
	import { Badge } from "@/components/ui/svelte";
	import { getResourceKindVisual } from "@/app/svelte/resourceVisuals";
	import { formatCompactResourceMetrics, resourceMetricFor, TOPOLOGY_METRICS, type ResourceMetricIndex } from "@/lib/resource-metrics";
	import { cnfast } from "@/lib/utils";
	import { smartKubernetesName } from "./ownership-node-name";
	import {
		topologyRailTone,
		topologyReadyText,
		topologyRestartTone,
		type FlowTopologyNode,
		type FlowTopologyNodeData,
		type TopologyStoplightTone,
	} from "./topology";

	let {
		data,
		selected,
		targetPosition = Position.Left,
		sourcePosition = Position.Right,
	}: NodeProps<FlowTopologyNode> = $props();

	// SAFETY: OwnershipMap renders this component only for FlowTopologyNode layout data.
	const nodeData = $derived(data as FlowTopologyNodeData);
	const node = $derived(nodeData.node);
	const visual = $derived(getResourceKindVisual(node?.kind ?? nodeData.kind ?? "Resource"));
	const Icon = $derived(visual.icon);
	const displayName = $derived(
		node ? smartKubernetesName(node.name, node.kind) : nodeData.label,
	);
	const kindLabel = $derived((node?.kind ?? nodeData.kind)?.toUpperCase());
	const scopeText = $derived(node?.namespace ?? "Cluster scoped");
	const age = $derived(node?.summary.age);
	const metricIndex = getContext<(() => ResourceMetricIndex | undefined) | undefined>(TOPOLOGY_METRICS);
	const metricHint = $derived(
		node ? formatCompactResourceMetrics(resourceMetricFor(metricIndex?.(), {
				cluster: node.summary.cluster, kind: node.kind, namespace: node.namespace, name: node.name,
			}, node.metrics ?? node.summary.metrics)) : undefined,
	);
	const portHint = $derived(
		nodeData.showPortHints && node?.portHints?.length
			? node.portHints.slice(0, 3).join(", ")
			: undefined,
	);
	const lifecycleStatus = $derived(node?.status || node?.health);
	const lifecycle = $derived(resourceLifecycle(node?.kind ?? "", node?.status));
	const updatesCurrent = getContext<(() => boolean) | undefined>(RESOURCE_ACTIVITY_CURRENT) ?? (() => true);
	const statusText = $derived(lifecycle?.label || portHint || lifecycleStatus || "No status");
	const readyText = $derived(topologyReadyText(node?.summary.ready, lifecycleStatus));
	const restartCount = $derived(node?.summary.restarts ?? 0);
	const restartText = $derived(
		restartCount > 0
			? `${restartCount} ${restartCount === 1 ? "restart" : "restarts"}`
			: undefined,
	);
	const metaText = $derived(
		[scopeText, age, metricHint].filter((value): value is string => Boolean(value)).join(" · "),
	);
	const restartTone = $derived(topologyRestartTone(restartCount));
	const railTone = $derived(
		topologyRailTone(lifecycleStatus, node?.summary.ready, node?.health),
	);
	const statusTitle = $derived(
		[statusText, readyText, metaText, restartText]
			.filter((value): value is string => Boolean(value))
			.join(" · "),
	);
	const isSelected = $derived(Boolean(selected || nodeData.selected));

	function stoplightClass(tone: TopologyStoplightTone): string {
		return `resource-topology-stoplight-${tone}`;
	}

</script>

<div class="relative h-full w-full overflow-visible" data-selected={isSelected ? "true" : undefined}>
	{#if nodeData.compact && node}
		<div class={cnfast("resource-topology-node flex h-full w-full items-center gap-2 rounded-lg border bg-surface-2 px-3 text-sm",
			nodeData.connected && (nodeData.referenceStop ? "outline-2 outline-violet-300/80" : "resource-topology-node-connected"),
			isSelected && "resource-topology-node-selected",
			nodeData.dimmed && "opacity-35")} title={nodeData.usage}>
			<Icon class={cnfast("size-4 shrink-0", visual.className)} aria-hidden="true" />
			<span class={cnfast("font-medium", visual.className)}>{node.kind}</span>
			<span class="truncate font-semibold" title={`${node.kind}/${node.name}`}>{displayName}</span>
		</div>
	{:else}
	<Handle
		type="target"
		position={targetPosition}
		isConnectable={false}
		style="opacity: 0"
	/>
	<Handle
		type="source"
		position={sourcePosition}
		isConnectable={false}
		style="opacity: 0"
	/>
	<div
		class={cnfast(
			"resource-topology-node relative flex h-full min-h-[90px] w-full flex-col overflow-hidden rounded-[8px] border px-3.5 py-2.5 pl-4 text-left text-xs transition-opacity",
			"svelte-ownership-resource-node bg-card text-card-foreground",
			lifecycle?.progress && node?.health !== "degraded" ? "resource-topology-stoplight-info" : stoplightClass(railTone),
			visual.surfaceClassName,
			nodeData.connected && (nodeData.referenceStop ? "outline-2 outline-violet-300/80" : "resource-topology-node-connected"),
			isSelected && "resource-topology-node-selected",
			nodeData.dimmed && "opacity-35",
		)}
	>
		<div class="grid min-w-0 grid-cols-[1.5rem_minmax(0,1fr)_auto] items-center gap-x-2">
			<span class="resource-topology-kind-icon flex size-6 shrink-0 items-center justify-center rounded-md border">
				<Icon class={cnfast("size-3.5 shrink-0", visual.className)} aria-hidden="true" />
			</span>
			<span
				class="min-w-0 truncate text-sm font-semibold text-foreground"
				title={node ? `${node.kind}/${node.name}` : displayName}
			>
				{displayName}
			</span>
			{#if node && kindLabel}
				<span
					class="resource-topology-kind-label max-w-[5.75rem] shrink-0 truncate text-[0.625rem] font-semibold uppercase leading-4"
					title={node.kind}
				>
					{kindLabel}
				</span>
			{/if}
		</div>

		{#if node && metaText}
			<div
				class="mt-px min-w-0 truncate pl-8 text-xs leading-4.5 text-muted-foreground"
				title={metaText}
			>
				{metaText}
			</div>
		{/if}

		<div
			class="mt-auto ml-8 flex min-w-0 items-center gap-1.5 border-t border-border/35 pt-1.5 text-xs leading-4.5"
			title={statusTitle}
		>
			{#if lifecycle}
				<span class={lifecycle.tone === "info" ? "text-sky-700 dark:text-sky-300" : lifecycle.tone === "warning" ? "text-amber-700 dark:text-amber-300" : "text-destructive"}>
					{#if lifecycle.progress}<ResourceActivityIcon active={updatesCurrent()} />{:else if lifecycle.tone === "warning"}<Pause class="size-3 shrink-0" aria-hidden="true" />{:else}<CircleAlert class="size-3 shrink-0" aria-hidden="true" />{/if}
				</span>
			{:else}
			<span
				class={cnfast(
					"resource-topology-status-dot size-2 shrink-0 rounded-full",
					`resource-topology-chip-${railTone}`,
				)}
			></span>
			{/if}
			<span class={cnfast("-mx-0.5 min-w-0 truncate px-0.5 font-semibold", lifecycle?.tone === "info" ? "text-sky-700 dark:text-sky-300" : lifecycle?.tone === "error" ? "text-destructive" : "text-foreground/85")}>{statusText}</span>
			{#if readyText}
				<span class="shrink-0 text-muted-foreground" aria-hidden="true">•</span>
				<span class="-mx-0.5 min-w-0 truncate px-0.5 font-semibold text-foreground/85">{readyText}</span>
			{/if}
			{#if restartText}
				<Badge
					variant="outline"
					class={cnfast(
						"resource-topology-restart-badge ml-auto h-5 max-w-[8.625rem] shrink-0 rounded-sm px-2 text-[0.6875rem] font-bold leading-4 tabular-nums shadow-none",
						`resource-topology-chip-${restartTone}`,
					)}
				>
					<span class="truncate">{restartText}</span>
				</Badge>
			{/if}
			{#if nodeData.usage}
				<span title={nodeData.usage} class="ml-auto inline-flex h-5 min-w-0 max-w-44 items-center rounded-[5px] border border-violet-300/55 bg-violet-500/25 px-1.5 text-xs font-semibold text-violet-900 dark:text-violet-100">
					<span class="truncate">{nodeData.usage}</span>
				</span>
			{/if}
		</div>
	</div>
	{/if}
</div>
