<script lang="ts">
	import { createQuery } from "@tanstack/svelte-query";
	import { onDestroy } from "svelte";
	import { Badge, Button, Spinner } from "@/components/ui/svelte";
	import { builtinTarget } from "@/features/resources/targetCatalog";
	import { messageFromError } from "@/lib/error-redaction";
	import { createFiniteReadRequest, finiteRead } from "@/lib/finite-read-lifecycle";
	import { loadingDelay } from "@/lib/loading-delay.svelte";
	import { workloadPartial } from "@/lib/partial-evidence";
	import { queryKeys } from "@/lib/queryKeys";
	import { cancelBackendRequests, getResourceDetails, getWorkloadDiagnosis, isAppError, type TauriClient } from "@/lib/tauri";
	import type { ResourceSummary } from "@/lib/types";
	import { diagnosisBlocks, type DiagnosisRow } from "./workload-diagnosis";

	let { client, resource, uid, kubeconfigSourceKey, formatTime, onInspect }: {
		client: TauriClient;
		resource: ResourceSummary;
		uid: string | undefined;
		kubeconfigSourceKey?: string;
		formatTime: (timestamp: string) => string;
		/** Opens another object, on the logs of `container` when it is set. */
		onInspect: (resource: ResourceSummary, container?: string) => void;
	} = $props();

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

	let opening = $state("");
	let openError = $state("");
	onDestroy(() => {
		if (opening) void cancelBackendRequests(client, opening).catch(() => {});
		opening = "";
	});

	function canOpen({ open }: DiagnosisRow): boolean {
		return Boolean(open?.apiVersion && builtinTarget({ kind: open.kind, apiVersion: open.apiVersion }));
	}

	/** Reads the exact object first, so a replaced or deleted one is reported here instead of opened. */
	async function openRow({ open: target, logs }: DiagnosisRow) {
		if (!target || opening) return;
		const request = createFiniteReadRequest("diagnosis", "diagnosis-target");
		opening = request.requestId;
		openError = "";
		try {
			const { summary } = await getResourceDetails(client, target.cluster, target.kind, target.name,
				target.namespace, kubeconfigSourceKey, { ...request, cancelScope: request.requestId });
			if (opening !== request.requestId) return;
			if (target.uid && summary.uid !== target.uid) openError = `${target.kind} ${target.name} has been replaced.`;
			else onInspect(summary, logs);
		} catch (cause) {
			if (opening !== request.requestId) return;
			const kind = isAppError(cause) ? cause.kind : undefined;
			openError = kind === "notFound" ? `${target.kind} ${target.name} no longer exists.`
				: kind === "forbidden" ? `Permission denied for ${target.kind} ${target.name}.`
				: `Could not read ${target.kind} ${target.name}.`;
		} finally {
			if (opening === request.requestId) opening = "";
		}
	}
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
			<div class="rounded-md border bg-background/70 p-3 text-xs">
				<h3 class="font-semibold">{block.title}</h3>
				{#if block.note}<p class="mt-1 text-muted-foreground">{block.note}</p>{/if}
				<dl class="mt-1">
					{#each block.rows as row, index (index)}
						<div class="grid grid-cols-[7rem_minmax(0,1fr)] gap-2 border-b py-1.5 last:border-b-0">
							<dt class="break-words text-muted-foreground">{row.label}</dt>
							<dd class="flex items-start justify-between gap-2 font-semibold">
								<span class="min-w-0 break-words">{row.value}</span>
								{#if row.open && canOpen(row)}
									<Button variant="outline" size="xs" class="shrink-0" disabled={Boolean(opening)}
										aria-label={row.logs ? `Open logs of ${row.logs} in ${row.open.name}` : `Open ${row.open.kind} ${row.open.name}`}
										onclick={() => openRow(row)}>{row.logs ? "Logs" : "Open"}</Button>
								{/if}
							</dd>
						</div>
					{/each}
				</dl>
			</div>
		{/each}
		{#if openError}<p role="status" class="text-xs text-destructive">{openError}</p>{/if}
	</section>
{/if}
