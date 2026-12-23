<script lang="ts">
	import { createQuery } from "@tanstack/svelte-query";
	import { ExternalLink, RefreshCw } from "lucide-svelte";
	import FriendlyError from "@/components/FriendlyError.svelte";
	import { Badge, Button, Spinner } from "@/components/ui/svelte";
	import { finiteRead } from "@/lib/finite-read-lifecycle";
	import { loadingDelay } from "@/lib/loading-delay.svelte";
	import { queryKeys } from "@/lib/queryKeys";
	import { settingsStore } from "@/lib/settings-store";
	import { getSourceConsumers, type TauriClient } from "@/lib/tauri";
	import type { ResourceSummary } from "@/lib/types";
	import type { WorkspaceReadContext } from "@/lib/workspaceReadContext";
	import { zonedTimestamp } from "./delivery-trace";
	import { compactToneBadgeClass, toneBadgeVariant } from "./detailPresentation";
	import { type ConsumersTarget, consumersView } from "./source-consumers";

	let {
		client,
		resource,
		target,
		workspace,
		onInspect,
	}: {
		client: TauriClient;
		resource: ResourceSummary;
		target: ConsumersTarget;
		workspace: WorkspaceReadContext;
		onInspect: (resource: ResourceSummary) => void;
	} = $props();

	const source = $derived(workspace.kubeconfigSourceKey);
	const scope = $derived({
		contexts: workspace.clusterContexts.filter((context) => context !== resource.cluster),
		namespaces: [...workspace.namespaceScope],
	});
	const queryKey = $derived(queryKeys.sourceConsumers(resource, source, target.uid, scope));
	const requestKey = $derived(JSON.stringify(queryKey));
	/** The lookup the user asked for. Another object or scope waits for its own request. */
	let requested = $state<string>();
	const started = $derived(!target.onRequest || requested === requestKey);
	const query = createQuery(() => ({
		...finiteRead({
			queryKey,
			label: "detail.consumers",
			read: (cancellable) => {
				const { kind, namespace, name, uid } = target;
				return getSourceConsumers(client, resource.cluster, { kind, namespace, name, uid }, scope, source, cancellable);
			},
		}),
		enabled: started,
		retry: false,
		staleTime: 30_000,
	}));
	const loading = loadingDelay(() => started && query.isPending);
	const found = $derived(started ? query.data : undefined);
	const view = $derived(found && consumersView(found));
	const title = $derived(target.onRequest ? "Sources also used by" : "Used by");
</script>

<section aria-label={title} class="@container mb-3 flex min-w-0 flex-col gap-3 rounded-md border bg-background/70 p-3 text-xs">
	<div class="flex min-h-7 flex-wrap items-center gap-2">
		<h3 class="font-semibold uppercase text-muted-foreground">{title}</h3>
		{#if found && !loading.active}
			{#if !found.complete}
				<Badge variant={toneBadgeVariant("warning")} class={compactToneBadgeClass("warning")}>Incomplete</Badge>
			{/if}
			<Button type="button" variant="ghost" size="icon-sm" class="ml-auto" aria-label="Refresh consumers"
				disabled={query.isFetching} onclick={() => void query.refetch()}>
				<RefreshCw />
			</Button>
		{/if}
	</div>
	{#if !started}
		<p class="text-muted-foreground">Search every context of this workspace for what else uses the repositories this {resource.kind} declares.</p>
		<div>
			<Button type="button" variant="outline" size="sm" onclick={() => (requested = requestKey)}>Find consumers</Button>
		</div>
	{:else if loading.active}
		{#if loading.shown}
			<div class="flex items-center gap-2 text-muted-foreground"><Spinner /><span>Looking for consumers</span></div>
		{/if}
	{:else}
		{#if query.isError}
			<FriendlyError
				error={query.error}
				mode={found ? "compact" : "full"}
				context={{ operation: "detailsLoad", fallbackTitle: found ? "Failed to refresh consumers" : "Failed to look up consumers" }}
			/>
			<div>
				<Button type="button" variant="outline" size="sm" disabled={query.isFetching} onclick={() => void query.refetch()}>Retry consumers</Button>
			</div>
		{/if}
		{#if found && view}
			<div class="flex flex-col gap-1">
				<p class="break-words text-sm">{found.summary}</p>
				{#each view.origins as origin, index (index)}
					<p class="wrap-anywhere text-muted-foreground">{origin}</p>
				{/each}
			</div>
			{#if view.gaps.length > 0}
				<div role="group" aria-label="Missing coverage" class="flex flex-col gap-1.5 rounded-md border border-amber-500/35 bg-amber-500/5 p-3">
					<div class="font-semibold">Missing coverage</div>
					{#each view.gaps as gap, index (index)}<p class="break-words">{gap}</p>{/each}
				</div>
			{/if}
			{#each view.contexts as context (context.name)}
				<section aria-label={`Consumers in ${context.name}`} class="flex min-w-0 flex-col border-t pt-3">
					<h4 class="wrap-anywhere font-semibold leading-6">{context.name}</h4>
					<ul>
						{#each context.rows as row, index (index)}
							<li aria-label={row.title} class="border-b py-2 last:border-b-0" style:padding-left={`${(row.depth - 1) * 0.75}rem`}>
								<div class="flex items-start gap-1">
									<span class="min-w-0 py-0.5 font-mono font-semibold leading-5 [overflow-wrap:anywhere]">{row.title}</span>
									{#if row.open}
										{@const open = row.open}
										<Button type="button" variant="ghost" size="icon-sm" class="shrink-0" aria-label={open.label} title={open.label} onclick={() => onInspect(open.resource)}>
											<ExternalLink />
										</Button>
									{/if}
								</div>
								<div class="flex flex-wrap items-center gap-2 pb-1">
									<Badge variant={toneBadgeVariant(row.state.tone)} class={compactToneBadgeClass(row.state.tone)}>{row.state.label}</Badge>
									<span>{row.basis}</span>
								</div>
								{#if row.through}<p class="[overflow-wrap:anywhere]">{row.through}</p>{/if}
								{#each row.notes as note, noteIndex (noteIndex)}<p class="break-words">{note}</p>{/each}
								{#each row.evidence as line, lineIndex (lineIndex)}
									<p class="wrap-anywhere text-[0.6875rem] text-muted-foreground">{line}</p>
								{/each}
							</li>
						{/each}
					</ul>
				</section>
			{/each}
			{#if view.notSearched}<p class="break-words text-muted-foreground">{view.notSearched}</p>{/if}
			<p class="text-muted-foreground">Read {zonedTimestamp(found.readAt, $settingsStore.timestampTimezone)}</p>
		{/if}
	{/if}
</section>
