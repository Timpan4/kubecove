<script lang="ts">
	import { createQuery } from "@tanstack/svelte-query";
	import type { Snippet } from "svelte";
	import { formatExactTimestamp } from "@/components/timestamp-format";
	import { Button, SegmentedControl, Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@/components/ui/svelte";
	import type { AreaConnection } from "@/lib/area-props";
	import type { CostGrouping } from "@/lib/external-metrics-types";
	import { finiteRead } from "@/lib/finite-read-lifecycle";
	import { loadingDelay } from "@/lib/loading-delay.svelte";
	import { queryKeys } from "@/lib/queryKeys";
	import { settingsStore } from "@/lib/settings-store";
	import { getCostAllocation, listExternalProviders } from "@/lib/tauri";
	import type { ResourceSummary } from "@/lib/types";
	import Choice from "./Choice.svelte";
	import { COST_RANGES, costCells, type CostRange, costRowName, costWindow, idleCostText, workloadCost } from "./cost";
	import ExternalSection from "./ExternalSection.svelte";
	import { COVERAGE } from "./history";
	import ProvidersDialog from "./ProvidersDialog.svelte";
	import ReadError from "./ReadError.svelte";

	let { client, context, kubeconfigEnvVar, title, namespaces, active = true, workload, withoutProvider, controls }: AreaConnection & {
		title: string;
		/** Empty asks for the whole cluster. */
		namespaces: readonly string[];
		active?: boolean;
		/** Shows one workload instead of the allocation of the namespaces. */
		workload?: ResourceSummary;
		/** What the cluster itself reports, in CPU and memory units. */
		withoutProvider?: string;
		controls?: Snippet;
	} = $props();

	let open = $state(false);
	let range = $state<CostRange>("24h");
	let groupBy = $state<CostGrouping>("namespace");
	let providerChoice = $state<string | null>(null);
	const grouping = $derived<CostGrouping>(workload ? "workload" : groupBy);

	const providersQuery = createQuery(() => ({
		queryKey: queryKeys.externalProviders(context, kubeconfigEnvVar),
		queryFn: () => listExternalProviders(client, { clusterContext: context, kubeconfigEnvVar }),
		enabled: open && active,
		retry: false,
	}));
	const providers = $derived((providersQuery.data?.providers ?? []).filter(({ kind }) => kind === "openCost"));
	const provider = $derived(providers.find(({ id }) => id === providerChoice) ?? providers[0]);

	const costQuery = createQuery(() => ({
		...finiteRead({
			queryKey: queryKeys.costAllocation(context, [...namespaces], provider?.id ?? "", grouping, range, kubeconfigEnvVar, workload),
			label: "cost.allocation",
			read: (cancellable) => getCostAllocation(client, {
				providerId: provider?.id ?? "",
				clusterContext: context,
				namespaces: [...namespaces],
				grouping,
				...(workload && { workload: { kind: workload.kind, namespace: workload.namespace ?? "", name: workload.name } }),
				...costWindow(range, Date.now()),
				kubeconfigEnvVar,
			}, cancellable),
		}),
		enabled: open && active && provider !== undefined,
		retry: false,
		staleTime: 300_000,
	}));
	const cost = $derived(costQuery.data);
	const shown = $derived(cost && workload ? workloadCost(cost, workload) : { rows: cost?.rows ?? [], note: undefined });
	const rows = $derived(shown.rows);
	const loading = loadingDelay(() => open && (providersQuery.isLoading || costQuery.isLoading));
	const time = (seconds: number) => formatExactTimestamp(new Date(seconds * 1000).toISOString(), $settingsStore.timestampTimezone) ?? "";
</script>

<ExternalSection {title} bind:open>
	{@render controls?.()}
	<!-- One place for the dialog, so that it stays open while the first provider is added or the last one removed. -->
	<div class="flex flex-wrap items-center gap-2">
		{#if provider}
			<SegmentedControl value={range} options={[...COST_RANGES]} onChange={(value) => (range = value)} ariaLabel="Time range" />
			{#if !workload}
				<SegmentedControl value={groupBy} options={[{ value: "namespace", label: "Namespace" }, { value: "workload", label: "Workload" }]} onChange={(value) => (groupBy = value)} ariaLabel="Group by" />
			{/if}
			{#if providers.length > 1}
				<Choice label="Provider" value={provider.id} options={providers.map(({ id, name }) => ({ value: id, label: name }))} onChange={(id) => (providerChoice = id)} />
			{/if}
		{:else if providersQuery.isSuccess}
			<div class="text-muted-foreground">
				<p>No cost provider is registered for {context}. Use shows in CPU and memory units.</p>
				{#if withoutProvider}<p>{withoutProvider}</p>{/if}
			</div>
		{/if}
		<div class="ml-auto flex gap-2">
			{#if provider}<Button variant="outline" size="xs" disabled={costQuery.isFetching} onclick={() => void costQuery.refetch()}>Refresh</Button>{/if}
			<ProvidersDialog {client} {context} {kubeconfigEnvVar} />
		</div>
	</div>
	{#if providersQuery.isError}
		<ReadError title="Metrics providers could not be read" error={providersQuery.error} retrying={providersQuery.isFetching} onRetry={() => void providersQuery.refetch()} />
	{:else if provider}
		{#if costQuery.isError}
			<ReadError title="Cost could not be read" error={costQuery.error} retrying={costQuery.isFetching} onRetry={() => void costQuery.refetch()} />
		{:else if cost}
			<div class="flex flex-col gap-1 text-muted-foreground">
				<p>Allocation from {cost.providerName}, {time(cost.start)} to {time(cost.end)}.</p>
				{#if cost.coverage !== "complete"}<p class="text-amber-600 dark:text-amber-400">{COVERAGE[cost.coverage]}</p>{/if}
				{#if cost.message}<p>{cost.message}</p>{/if}
				{#each cost.gaps as gap (gap.start)}
					<p><span>{time(gap.start)} to {time(gap.end)}:</span> <span>{gap.message}</span></p>
				{/each}
			</div>
			{#if rows.length}
				{#if shown.note}<p>{shown.note}</p>{/if}
				<div class="overflow-x-auto">
					<Table class="text-xs">
						<TableHeader>
							<TableRow>
								<TableHead class="h-8 px-1.5">{grouping === "workload" ? "Workload" : "Namespace"}</TableHead>
								{#each ["CPU", "Memory", "Cost", "Covered"] as header (header)}<TableHead class="h-8 px-1.5 text-right">{header}</TableHead>{/each}
							</TableRow>
						</TableHeader>
						<TableBody>
							{#each rows as row, index (index)}
								<TableRow>
									<th scope="row" class="px-1.5 py-2 text-left font-medium [overflow-wrap:anywhere]">{costRowName(row)}</th>
									{#each costCells(row, cost.currency) as cell, column (column)}<TableCell class="px-1.5 text-right whitespace-normal tabular-nums">{cell}</TableCell>{/each}
								</TableRow>
							{/each}
						</TableBody>
					</Table>
				</div>
			{:else}
				<p class="font-medium">Cost unavailable</p>
				{#if shown.note}<p class="text-muted-foreground">{shown.note}</p>{/if}
			{/if}
			<div class="flex flex-col gap-1 text-muted-foreground">
				{#if !cost.currency}<p>Currency not reported by OpenCost.</p>{/if}
				{#if !workload}<p>{idleCostText(cost)}</p>{/if}
				{#if cost.method}<p>{cost.method}</p>{/if}
			</div>
		{/if}
	{/if}
	{#if loading.shown}<p role="status" class="text-muted-foreground">Loading cost…</p>{/if}
</ExternalSection>
