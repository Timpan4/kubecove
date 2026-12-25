<script lang="ts">
	import { createQuery, useQueryClient } from "@tanstack/svelte-query";
	import { onDestroy } from "svelte";
	import AreaSection from "@/components/AreaSection.svelte";
	import { Button, Spinner } from "@/components/ui/svelte";
	import { capacityApplies, capacityView } from "@/features/resource-detail/capacity-chain";
	import { cachedReads } from "@/features/resource-detail/details-reads.svelte";
	import DiagnosisBlockCard from "@/features/resource-detail/DiagnosisBlockCard.svelte";
	import EvidenceDisclosure from "@/features/resource-detail/EvidenceDisclosure.svelte";
	import { ExactObjectOpener } from "@/features/resource-detail/exactObjectOpener.svelte";
	import SectionLink from "@/features/resource-detail/SectionLink.svelte";
	import { showSection } from "@/features/resource-detail/show-section";
	import type { AreaDetailProps } from "@/lib/area-props";
	import { messageFromError } from "@/lib/error-redaction";
	import { finiteRead } from "@/lib/finite-read-lifecycle";
	import { loadingDelay } from "@/lib/loading-delay.svelte";
	import { queryKeys } from "@/lib/queryKeys";
	import { settingsStore } from "@/lib/settings-store";
	import { getCapacityChain } from "@/lib/tauri";
	import { formatExactTimestamp } from "@/components/timestamp-format";
	import type { ResourceSummary } from "@/lib/types";
	import type { WorkloadDiagnosis } from "@/lib/workload-diagnosis-types";

	let { client, context, kubeconfigEnvVar, target, onOpenResource }: AreaDetailProps = $props();

	const cache = useQueryClient();
	const uid = $derived(target.uid ?? undefined);
	let asked = $state(false);
	// The read lists every node and Pod, so only the button starts it.
	const query = createQuery(() => ({
		...finiteRead({
			queryKey: queryKeys.capacityChain(target, kubeconfigEnvVar, uid),
			label: "detail.capacity",
			read: (cancellable) => getCapacityChain(client, {
				clusterContext: context, kind: target.kind, name: target.name, namespace: target.namespace ?? "", uid, kubeconfigEnvVar,
			}, cancellable),
		}),
		enabled: asked,
		retry: false,
		gcTime: 0,
		staleTime: Number.POSITIVE_INFINITY,
	}));
	const loading = loadingDelay(() => asked && query.isPending);
	const diagnosis = cachedReads<"diagnosis">(cache, () => ({ diagnosis: queryKeys.workloadDiagnosis(target, kubeconfigEnvVar, uid) }));
	const time = (timestamp: string) => formatExactTimestamp(timestamp, $settingsStore.timestampTimezone, "millisecond") ?? timestamp;
	const view = $derived(query.data && !loading.active ? capacityView(query.data, diagnosis<WorkloadDiagnosis>("diagnosis"), time) : undefined);
	const limited = $derived(Boolean(query.data?.findings.length));

	const opener = new ExactObjectOpener(cache, () => ({ client, kubeconfigSourceKey: kubeconfigEnvVar }));
	onDestroy(() => opener.dispose());

	let body = $state<HTMLElement>();
	const onInspect = (resource: ResourceSummary) => onOpenResource(resource);
	function read() {
		if (query.isFetching) return;
		if (asked) void query.refetch();
		else asked = true;
	}
</script>

{#if capacityApplies(target)}
	<AreaSection title="Capacity">
		<div bind:this={body} class="flex flex-wrap items-center justify-between gap-2">
			<div role="status" class="flex min-w-0 items-center gap-2 text-muted-foreground">
				{#if loading.shown}
					<Spinner /><span>Reading capacity</span>
				{:else if query.data}
					<span>Read {time(query.data.readAt)}</span>
				{:else if !asked}
					<span>Compares what this {target.kind} requests with its autoscalers, quotas and nodes. Reads every node and Pod.</span>
				{/if}
			</div>
			<!-- One button through every state, so it keeps the keyboard focus. -->
			<Button variant="outline" size="xs" class="aria-disabled:opacity-50" aria-disabled={query.isFetching}
				aria-label={asked ? "Refresh capacity" : undefined} onclick={read}>{asked ? "Refresh" : "Explain capacity"}</Button>
		</div>
		{#if query.isError && !loading.active}
			<p role="status" class="break-words text-destructive">
				{query.data ? "Capacity refresh failed" : "Capacity unavailable"}: {messageFromError(query.error)}
			</p>
		{/if}
		{#if view}
			<DiagnosisBlockCard block={view.findings} {opener} {onInspect}
				class={limited ? "border-destructive/30 bg-destructive/5" : undefined} />
			{#each view.lead as block (block.title)}
				<DiagnosisBlockCard {block} {opener} {onInspect} />
			{/each}
			{#if view.stated}
				<SectionLink text={view.stated} title="Diagnosis" onShow={() => showSection(body?.closest('[role="tabpanel"]'), "diagnosis")} />
			{/if}
			{#if view.evidence.length > 0}
				<EvidenceDisclosure about="Capacity">
					{#each view.evidence as block (block.title)}
						<DiagnosisBlockCard {block} {opener} {onInspect} />
					{/each}
				</EvidenceDisclosure>
			{/if}
			{#if opener.error}<p role="status" class="text-destructive">{opener.error}</p>{/if}
		{/if}
	</AreaSection>
{/if}
