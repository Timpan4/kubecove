<script lang="ts">
	import { createQuery } from "@tanstack/svelte-query";
	import { Button, SegmentedControl } from "@/components/ui/svelte";
	import { openRbacVerifier } from "@/features/rbac/handoff";
	import type { AreaDetailProps } from "@/lib/area-props";
	import { isAppError, getMetricHistory, listExternalProviders } from "@/lib/tauri";
	import { finiteRead } from "@/lib/finite-read-lifecycle";
	import { loadingDelay } from "@/lib/loading-delay.svelte";
	import { queryKeys } from "@/lib/queryKeys";
	import Choice from "./Choice.svelte";
	import ExternalSection from "./ExternalSection.svelte";
	import { deniedPodRead, type MetricRange, metricWindow, RANGE_OPTIONS, seriesColors, TEMPLATES } from "./history";
	import MetricChart from "./MetricChart.svelte";
	import ProvidersDialog from "./ProvidersDialog.svelte";
	import ReadError from "./ReadError.svelte";

	let { client, context, kubeconfigEnvVar, target, active }: AreaDetailProps = $props();

	let open = $state(false);
	let range = $state<MetricRange>("6h");
	let providerChoice = $state<string | null>(null);

	const providersQuery = createQuery(() => ({
		queryKey: queryKeys.externalProviders(context, kubeconfigEnvVar),
		queryFn: () => listExternalProviders(client, { clusterContext: context, kubeconfigEnvVar }),
		enabled: open && active && supported,
		retry: false,
	}));
	const providers = $derived((providersQuery.data?.providers ?? []).filter(({ kind }) => kind === "prometheus"));
	const provider = $derived(providers.find(({ id }) => id === providerChoice) ?? providers[0]);

	const historyQuery = createQuery(() => ({
		...finiteRead({
			queryKey: queryKeys.metricHistory(target, provider?.id ?? "", range, kubeconfigEnvVar),
			label: "detail.metric-history",
			read: (cancellable) => getMetricHistory(client, {
				providerId: provider?.id ?? "",
				clusterContext: context,
				target: { kind: target.kind, namespace: target.namespace ?? "", name: target.name },
				templates: TEMPLATES,
				window: metricWindow(range, Date.now()),
				kubeconfigEnvVar,
			}, cancellable),
		}),
		enabled: open && active && provider !== undefined,
		retry: false,
		staleTime: 60_000,
	}));
	const history = $derived(historyQuery.data);
	const colors = $derived(seriesColors(history?.results ?? []));
	const loading = loadingDelay(() => open && (providersQuery.isLoading || historyQuery.isLoading));
	const denied = $derived(isAppError(historyQuery.error) && historyQuery.error.kind === "forbidden" ? deniedPodRead(historyQuery.error.message) : null);
	// A CronJob owns Jobs, and each Job has its own Pods.
	const supported = $derived(target.kind !== "CronJob");

	function inspectPermission() {
		if (!denied) return;
		openRbacVerifier({
			target: { kind: "resource", ...denied, namespace: target.namespace, ...(denied.verb === "get" && { name: target.name }) },
			sourceLabel: "Metric history",
		});
	}
</script>

<ExternalSection title="Metric history" bind:open>
	{#if !supported}
		<p class="text-muted-foreground">Metric history is available for Pods and the workloads that own them. Open a Job of this CronJob to see its history.</p>
	{:else}
		<!-- One place for the dialog, so that it stays open while the first provider is added or the last one removed. -->
		<div class="flex flex-wrap items-center gap-2">
			{#if provider}
				<SegmentedControl value={range} options={RANGE_OPTIONS} onChange={(value) => (range = value)} ariaLabel="Time range" />
				{#if providers.length > 1}
					<Choice label="Provider" value={provider.id} options={providers.map(({ id, name }) => ({ value: id, label: name }))} onChange={(id) => (providerChoice = id)} />
				{/if}
			{:else if providersQuery.isSuccess}
				<p class="text-muted-foreground">No metrics provider is registered for {context}.</p>
			{/if}
			<div class="ml-auto flex gap-2">
				{#if provider}<Button variant="outline" size="xs" disabled={historyQuery.isFetching} onclick={() => void historyQuery.refetch()}>Refresh</Button>{/if}
				<ProvidersDialog {client} {context} {kubeconfigEnvVar} />
			</div>
		</div>
		{#if providersQuery.isError}
			<ReadError title="Metrics providers could not be read" error={providersQuery.error} retrying={providersQuery.isFetching} onRetry={() => void providersQuery.refetch()} />
		{:else if provider}
			<p class="text-muted-foreground">Stored samples from {provider.name}. The live usage above comes from metrics-server.</p>
			{#if historyQuery.isError}
				<ReadError title="Metric history could not be read" error={historyQuery.error} retrying={historyQuery.isFetching} onRetry={() => void historyQuery.refetch()} />
				{#if denied}<Button class="self-start" variant="outline" size="xs" onclick={inspectPermission}>Inspect required permission</Button>{/if}
			{:else if history}
				{#if history.message}<p class="text-muted-foreground">{history.message}</p>{/if}
				{#each history.results as result (result.template)}
					<MetricChart {result} window={history.window} {colors} />
				{/each}
			{/if}
		{/if}
		{#if loading.shown}<p role="status" class="text-muted-foreground">Loading metric history…</p>{/if}
	{/if}
</ExternalSection>
