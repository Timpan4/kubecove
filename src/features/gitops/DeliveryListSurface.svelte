<script lang="ts">
	import { ArrowLeft, GitBranch, RefreshCw } from "lucide-svelte";
	import { createQueries, useQueryClient } from "@tanstack/svelte-query";
	import VirtualCollection from "@/components/VirtualCollection.svelte";
	import { STATUS_BADGE_STYLES } from "@/components/status-badge-styles";
	import { formatExactTimestamp } from "@/components/timestamp-format";
	import { Badge, Button, SegmentedControl } from "@/components/ui/svelte";
	import { messageFromFriendlyError } from "@/lib/friendly-errors";
	import { queryKeys } from "@/lib/queryKeys";
	import { settingsStore } from "@/lib/settings-store";
	import { createTauriClient, detectArgoCD, detectFlux, listArgoApplications, listFluxResources } from "@/lib/tauri";
	import type { FluxResourceKind, ResourceSummary } from "@/lib/types";
	import type { WorkspaceReadContext } from "@/lib/workspaceReadContext";
	import {
		DELIVERY_GROUPINGS,
		contextCoverage,
		coverageHeadline,
		cutNotice,
		deliveryEntries,
		deliveryFacts,
		deliveryRowLabel,
		deliveryRows,
		deliveryTotals,
		problemStyle,
		type ContextDeliveries,
		type DeliveryGrouping,
		type DeliveryRead,
	} from "./delivery-list";

	let {
		readContext,
		onBack,
		onResourceInspect,
	}: {
		readContext: WorkspaceReadContext;
		onBack: () => void;
		onResourceInspect: (resource: ResourceSummary) => void;
	} = $props();

	const client = createTauriClient();
	const queryClient = useQueryClient();
	const contexts = $derived(readContext.clusterContexts);
	const source = $derived(readContext.kubeconfigSourceKey);
	const ready = $derived(readContext.sourceReady);
	let grouping = $state<DeliveryGrouping>("problem");

	// The same keys as the GitOps page, so a context it already read is not read again.
	const argoDetection = createQueries(() => ({
		queries: contexts.map((context) => ({
			queryKey: queryKeys.argoDetect(context, source),
			queryFn: () => detectArgoCD(client, context, source),
			enabled: ready,
			staleTime: 60_000,
		})),
	}));
	const fluxDetection = createQueries(() => ({
		queries: contexts.map((context) => ({
			queryKey: queryKeys.fluxDetect(context, source),
			queryFn: () => detectFlux(client, context, source),
			enabled: ready,
			staleTime: 60_000,
		})),
	}));
	const applications = createQueries(() => ({
		queries: contexts.map((context, index) => ({
			queryKey: queryKeys.argoApps(context, source),
			queryFn: () => listArgoApplications(client, context, source),
			enabled: ready && argoDetection[index]?.data === true,
			staleTime: 15_000,
		})),
	}));
	const fluxKinds = $derived(contexts.flatMap((context, index) => {
		const detected = fluxDetection[index]?.data;
		const kinds = detected?.detected ? detected.kinds : [];
		return kinds.filter((kind) => kind.kind === "Kustomization" || kind.kind === "HelmRelease").map((kind) => ({ context, kind }));
	}));
	const fluxLists = createQueries(() => ({
		queries: fluxKinds.map(({ context, kind }) => ({
			queryKey: queryKeys.fluxResources(context, kind, source),
			queryFn: () => listFluxResources(client, context, kind, source),
			enabled: ready,
			staleTime: 15_000,
		})),
	}));

	interface Settled {
		isPending: boolean;
		error: unknown;
		dataUpdatedAt: number;
	}
	function read(label: string, query: Settled, items: DeliveryRead["items"]): DeliveryRead {
		return {
			label,
			pending: query.isPending,
			error: query.error ? messageFromFriendlyError(query.error) : null,
			items,
			readAt: query.dataUpdatedAt,
		};
	}
	const fluxLabel = (kind: FluxResourceKind) => (kind.kind === "HelmRelease" ? "HelmReleases" : "Kustomizations");
	const deliveries = $derived(contexts.map((context, index): ContextDeliveries => {
		const argo = argoDetection[index];
		const flux = fluxDetection[index];
		const apps = applications[index];
		const reads: DeliveryRead[] = [];
		if (!argo || argo.isPending || argo.error) reads.push(read("Argo CD detection", argo ?? { isPending: true, error: null, dataUpdatedAt: 0 }, []));
		if (argo?.data && apps) reads.push(read("Applications", apps, (apps.data?.items ?? []).map((item) => ({ type: "argoApp", item }))));
		if (!flux || flux.isPending || flux.error) reads.push(read("Flux detection", flux ?? { isPending: true, error: null, dataUpdatedAt: 0 }, []));
		fluxKinds.forEach((list, position) => {
			const query = fluxLists[position];
			if (list.context !== context || !query) return;
			reads.push(read(fluxLabel(list.kind), query, (query.data?.items ?? []).map((item) => ({ type: "flux", item }))));
		});
		return {
			context,
			reads,
			// A failed refresh keeps the earlier answer, which no longer proves that a provider is missing.
			absent: [
				...(argo?.data === false && !argo.error ? ["Argo CD" as const] : []),
				...(flux?.data?.detected === false && !flux.error ? ["Flux" as const] : []),
			],
		};
	}));
	const coverage = $derived(deliveries.map(contextCoverage));
	const headline = $derived(coverageHeadline(coverage));
	const rows = $derived(deliveryRows(deliveries));
	const cut = $derived(cutNotice(rows));
	const entries = $derived(deliveryEntries(rows, grouping, contexts));
	const fetching = $derived([...argoDetection, ...fluxDetection, ...applications, ...fluxLists].some((query) => query.isFetching));

	function refresh() {
		const keys = [
			...contexts.flatMap((context) => [
				queryKeys.argoDetect(context, source),
				queryKeys.fluxDetect(context, source),
				queryKeys.argoApps(context, source),
			]),
			...fluxKinds.map(({ context, kind }) => queryKeys.fluxResources(context, kind, source)),
		];
		for (const queryKey of keys) void queryClient.invalidateQueries({ queryKey, exact: true });
	}
	const readTime = (time: number) => formatExactTimestamp(new Date(time).toISOString(), $settingsStore.timestampTimezone, "second");
</script>

<section class="flex w-full flex-col gap-4 px-3 py-4 md:px-5 md:py-5">
	<header class="flex flex-wrap items-center gap-3">
		<GitBranch class="size-5 text-muted-foreground" />
		<h2 class="font-heading text-lg font-semibold">All deliveries</h2>
		<Button type="button" variant="outline" size="sm" disabled={fetching} onclick={refresh}>
			<RefreshCw data-icon="inline-start" />Refresh deliveries
		</Button>
		<Button type="button" variant="ghost" size="sm" onclick={onBack}>
			<ArrowLeft data-icon="inline-start" />GitOps in {readContext.clusterContext}
		</Button>
	</header>

	<section class="rounded-lg border bg-surface-1 px-3 py-2.5 text-xs shadow-sm" aria-label="Delivery list coverage">
		<p role="status" class={headline.complete ? "font-medium" : "font-medium text-amber-700 dark:text-amber-300"}>{headline.text}</p>
		<ul class="mt-2 space-y-1.5">
			{#each coverage as context (context.context)}
				<li aria-label={`Coverage of ${context.context}`}>
					<div class="flex flex-wrap items-baseline gap-x-2">
						<span class="font-medium wrap-anywhere">{context.context}</span>
						<span class="text-muted-foreground">{context.summary}</span>
						{#if context.readAt > 0}<span class="text-muted-foreground tabular-nums">read {readTime(context.readAt)}</span>{/if}
					</div>
					{#each context.gaps as gap}
						<p class="mt-0.5 break-words text-amber-700 dark:text-amber-300">{gap}</p>
					{/each}
				</li>
			{/each}
		</ul>
		<p class="mt-2 text-muted-foreground">
			Taken from the last report of each controller, without reading live Pods. Open a row for its delivery trace. Controller health is on the GitOps page of the primary context.
		</p>
	</section>

	<div class="flex flex-wrap items-center justify-between gap-3">
		<span class="text-xs text-muted-foreground tabular-nums">{deliveryTotals(rows)}</span>
		<SegmentedControl
			value={grouping}
			options={[...DELIVERY_GROUPINGS]}
			onChange={(value: DeliveryGrouping) => (grouping = value)}
			ariaLabel="Group deliveries by"
		/>
	</div>
	{#if cut}<p class="text-xs text-amber-700 dark:text-amber-300">{cut}</p>{/if}

	{#if rows.length === 0}
		<p class="py-8 text-center text-sm text-muted-foreground">
			{headline.complete ? "No Applications, Kustomizations or HelmReleases in these contexts." : "No delivery could be read yet."}
		</p>
	{:else}
		<div class="@container overflow-hidden rounded-lg border">
			<VirtualCollection items={entries} itemKey={(entry) => entry.key} estimateSize={132}>
				{#snippet children(entry)}
					{#if entry.type === "group"}
						<h3 class="flex items-baseline gap-2 border-b bg-muted/60 px-3 py-1.5 text-xs font-semibold">
							<span class="min-w-0 wrap-anywhere" data-delivery-group={entry.label}>{entry.label}</span>
							<span class="font-normal text-muted-foreground tabular-nums">{entry.count}</span>
						</h3>
					{:else}
						{@const { row } = entry}
						{@const style = problemStyle(row.facts.problem)}
						{@const tone = STATUS_BADGE_STYLES[style.tone]}
						<button
							type="button"
							class="block w-full cursor-pointer border-b px-3 py-2.5 text-left text-xs hover:bg-accent/40 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring"
							aria-label={deliveryRowLabel(row)}
							onclick={() => onResourceInspect(row.resource)}
						>
							<span class="flex flex-wrap items-center gap-x-2 gap-y-1">
								<Badge variant={tone.variant} class={tone.className}>{style.label}</Badge>
								<span class="min-w-0 text-sm font-medium wrap-anywhere">{row.name}</span>
								<span class="text-muted-foreground">{row.kind} in {row.namespace ?? "no namespace"}</span>
								<span class="rounded border px-1.5 py-0.5 font-medium wrap-anywhere">{row.context}</span>
								<span class="font-mono text-[0.7rem] text-muted-foreground wrap-anywhere">UID {row.uid ?? "not reported"}</span>
							</span>
							<span class="mt-1.5 block break-words">{row.facts.reason}</span>
							<span class="mt-2 grid grid-cols-2 gap-x-4 gap-y-1.5 @min-[42rem]:grid-cols-5">
								{#each deliveryFacts(row) as fact}
									<span class="min-w-0">
										<span class="block text-[0.7rem] text-muted-foreground">{fact.label}</span>
										<span class="block break-words">{fact.value}</span>
									</span>
								{/each}
							</span>
						</button>
					{/if}
				{/snippet}
			</VirtualCollection>
		</div>
	{/if}
</section>
