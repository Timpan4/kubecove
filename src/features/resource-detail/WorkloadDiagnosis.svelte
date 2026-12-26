<script lang="ts">
	import { createQuery, useQueryClient } from "@tanstack/svelte-query";
	import { onDestroy } from "svelte";
	import { Badge, Button, Spinner } from "@/components/ui/svelte";
	import { messageFromError } from "@/lib/error-redaction";
	import { finiteRead } from "@/lib/finite-read-lifecycle";
	import { loadingDelay } from "@/lib/loading-delay.svelte";
	import { workloadPartial } from "@/lib/partial-evidence";
	import { queryKeys } from "@/lib/queryKeys";
	import { getWorkloadDiagnosis, type TauriClient } from "@/lib/tauri";
	import type { LogTarget } from "@/lib/path-state";
	import type { ResourceSummary } from "@/lib/types";
	import DiagnosisBlockCard from "./DiagnosisBlockCard.svelte";
	import { ExactObjectOpener } from "./exactObjectOpener.svelte";
	import { diagnosisBlocks } from "./workload-diagnosis";

	let { client, resource, uid, kubeconfigSourceKey, formatTime, onInspect }: {
		client: TauriClient;
		resource: ResourceSummary;
		uid: string | undefined;
		kubeconfigSourceKey?: string;
		formatTime: (timestamp: string) => string;
		/** Opens another object, on `logs` when it is set. */
		onInspect: (resource: ResourceSummary, logs?: LogTarget) => void;
	} = $props();

	const cache = useQueryClient();
	const query = createQuery(() => ({
		...finiteRead({
			queryKey: queryKeys.workloadDiagnosis(resource, kubeconfigSourceKey, uid),
			label: "detail.diagnosis",
			read: (cancellable) => getWorkloadDiagnosis(client, resource, uid, kubeconfigSourceKey, cancellable),
		}),
		retry: false,
		staleTime: 30_000,
	}));
	const loading = loadingDelay(() => query.isPending);
	const blocks = $derived(query.data ? diagnosisBlocks(query.data, formatTime) : []);
	const partial = $derived(workloadPartial(query.data?.gaps ?? []));

	const opener = new ExactObjectOpener(cache, () => ({ client, kubeconfigSourceKey }));
	onDestroy(() => opener.dispose());
</script>

{#if loading.active}
	{#if loading.shown}
		<div class="flex items-center gap-2 text-xs text-muted-foreground"><Spinner /><span>Reading diagnosis</span></div>
	{/if}
{:else if blocks.length > 0 || query.isError}
	<section class="flex flex-col gap-2" aria-label="Diagnosis">
		<div class="flex flex-wrap items-center justify-between gap-2">
			<div class="flex flex-wrap items-center gap-2">
				<div class="text-xs font-semibold uppercase text-muted-foreground">Diagnosis</div>
				{#if partial}<Badge variant="outline" class="border-dashed">{partial}</Badge>{/if}
			</div>
			<div class="flex items-center gap-2">
				{#if query.data}<span class="text-xs text-muted-foreground">Read {formatTime(query.data.readAt)}</span>{/if}
				<Button variant="outline" size="xs" disabled={query.isFetching} aria-label="Refresh diagnosis" onclick={() => query.refetch()}>Refresh</Button>
			</div>
		</div>
		{#if query.isError}
			<p role="status" class="text-xs text-destructive">
				{query.data ? "Diagnosis refresh failed" : "Diagnosis unavailable"}: {messageFromError(query.error)}
			</p>
		{/if}
		{#each blocks as block (block.title)}
			<DiagnosisBlockCard {block} {opener} {onInspect} />
		{/each}
		{#if opener.error}<p role="status" class="text-xs text-destructive">{opener.error}</p>{/if}
	</section>
{/if}
