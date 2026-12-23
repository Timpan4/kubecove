<script lang="ts">
	import { createQuery, useQueryClient } from "@tanstack/svelte-query";
	import { onDestroy } from "svelte";
	import { Badge, Button, Spinner } from "@/components/ui/svelte";
	import { messageFromError } from "@/lib/error-redaction";
	import { createFiniteReadRequest, finiteRead } from "@/lib/finite-read-lifecycle";
	import { loadingDelay } from "@/lib/loading-delay.svelte";
	import { storagePartial } from "@/lib/partial-evidence";
	import { queryKeys } from "@/lib/queryKeys";
	import { type StorageDiagnosis, type StorageObject, storageObjectLabel } from "@/lib/storage-diagnosis";
	import { cancelBackendRequests, getStorageDiagnosis, isAppError, type TauriClient } from "@/lib/tauri";
	import type { ResourceSummary } from "@/lib/types";
	import StorageClaim from "./StorageClaim.svelte";
	import { readStorageObject } from "./storageObjectTarget";

	let { client, resource, uid, kubeconfigSourceKey, formatFullTimestamp, onResourceInspect }: {
		client: TauriClient;
		resource: ResourceSummary;
		uid?: string;
		kubeconfigSourceKey?: string;
		formatFullTimestamp: (timestamp: string | null | undefined) => string;
		onResourceInspect?: (resource: ResourceSummary) => void;
	} = $props();

	const cache = useQueryClient();
	// The parent keys this component by the object's identity, so the previous data is the same object's.
	const query = createQuery(() => ({
		...finiteRead({
			queryKey: queryKeys.storageDiagnosis(resource, kubeconfigSourceKey, uid, resource.status),
			label: "detail.storage",
			read: (request) =>
				getStorageDiagnosis(client, resource.cluster, resource.kind, resource.name, resource.namespace ?? "", uid, kubeconfigSourceKey, request),
		}),
		placeholderData: (previous: StorageDiagnosis | undefined) => previous,
		retry: false,
		staleTime: 30_000,
	}));
	const loading = loadingDelay(() => query.isPending);
	const partial = $derived(query.data && storagePartial(query.data));
	const denied = $derived(isAppError(query.error) && query.error.kind === "forbidden");

	let opening = $state("");
	let openError = $state<{ object: StorageObject; message: string } | null>(null);
	onDestroy(() => {
		if (opening) void cancelBackendRequests(client, opening).catch(() => {});
		opening = "";
	});

	async function open(object: StorageObject) {
		if (opening || !onResourceInspect) return;
		const request = createFiniteReadRequest("storage-object", "storage-object");
		opening = request.requestId;
		openError = null;
		const target = await readStorageObject(client, cache, resource.cluster, object, kubeconfigSourceKey, { ...request, cancelScope: request.requestId });
		if (opening !== request.requestId) return;
		opening = "";
		if (!target.ok) {
			openError = { object, message: target.message };
			return;
		}
		target.keep();
		onResourceInspect(target.resource);
	}
</script>

{#if query.isPending}
	{#if loading.shown}
		<div class="flex items-center gap-2 text-xs text-muted-foreground"><Spinner /><span>Reading storage</span></div>
	{/if}
{:else if !query.data || query.data.claims.length > 0}
	<section class="@container flex flex-col gap-2" aria-label="Storage diagnosis">
		<div class="flex flex-wrap items-center justify-between gap-2">
			<div class="flex flex-wrap items-center gap-2">
				<h3 class="text-xs font-semibold uppercase text-muted-foreground">Storage diagnosis</h3>
				{#if partial}<Badge variant="outline" class="border-dashed">{partial}</Badge>{/if}
			</div>
			<div class="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
				{#if query.data}
					<span>Read at <time datetime={query.data.readAt}>{formatFullTimestamp(query.data.readAt)}</time></span>
				{/if}
				<Button type="button" variant="outline" size="xs" aria-label="Refresh storage diagnosis" disabled={query.isFetching} onclick={() => query.refetch()}>
					{query.isFetching ? "Reading…" : "Refresh"}
				</Button>
			</div>
		</div>
		{#if query.isError}
			<p role="status" class="break-words text-xs text-destructive">
				{denied ? "Permission denied to read this storage." : `Could not read storage: ${messageFromError(query.error)}`}
			</p>
			{#if query.data}<p class="text-xs text-muted-foreground">Showing the last successful read.</p>{/if}
		{/if}
		{#if openError}
			<p role="status" class="break-words text-xs text-destructive">
				{storageObjectLabel(openError.object)}: {openError.message}
			</p>
		{/if}
		{#each query.data?.claims ?? [] as diagnosis (diagnosis.claim.object.name)}
			<StorageClaim {diagnosis} subject={query.data?.subject} busy={Boolean(opening)} onOpen={onResourceInspect ? open : undefined} />
		{/each}
		{#if query.data?.omittedClaims}
			<p class="text-xs text-muted-foreground">{query.data.omittedClaims} more claims were not read.</p>
		{/if}
	</section>
{/if}
