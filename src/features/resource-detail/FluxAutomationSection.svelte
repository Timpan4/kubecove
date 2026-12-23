<script lang="ts">
	import { createQuery } from "@tanstack/svelte-query";
	import { Badge, Button } from "@/components/ui/svelte";
	import type { FluxAutomationTarget, FluxAutomationTrace, FluxTraceObject } from "@/lib/flux-automation-types";
	import { messageFromError } from "@/lib/error-redaction";
	import { loadingDelay } from "@/lib/loading-delay.svelte";
	import { queryKeys } from "@/lib/queryKeys";
	import { getFluxAutomationTrace, type TauriClient } from "@/lib/tauri";
	import { compactToneBadgeClass, toneBadgeVariant } from "./detailPresentation";
	import { factFails, fluxAutomationTitle, objectName, objectTitle, STEP_LABELS, STEP_STATES, unsupportedText } from "./flux-automation";

	let {
		client,
		cluster,
		target,
		kubeconfigSourceKey,
		formatFullTimestamp,
	}: {
		client: TauriClient;
		cluster: string;
		target: FluxAutomationTarget;
		kubeconfigSourceKey?: string;
		formatFullTimestamp: (timestamp: string | null | undefined) => string;
	} = $props();

	const traceQuery = createQuery<FluxAutomationTrace>(() => {
		const source = kubeconfigSourceKey;
		const opened = { ...target };
		const context = cluster;
		return {
			queryKey: queryKeys.fluxAutomation(context, opened, source),
			queryFn: () => getFluxAutomationTrace(client, context, opened, source),
			retry: false,
			staleTime: 0,
		};
	});
	const loading = loadingDelay(() => traceQuery.isPending);
	const trace = $derived(traceQuery.data);
	const title = $derived(fluxAutomationTitle(target));
	const failure = $derived(trace ? "The path could not be refreshed. Showing the last read." : "The path could not be read.");
	const subject = $derived([cluster, target.kind, target.namespace, target.name, target.uid].join("/"));
	/** The refresh the user asked for. Other reads are not announced. */
	let refreshed = $state<{ subject: string; text: string }>();
	const announcement = $derived(refreshed?.subject === subject ? refreshed.text : "");
	const unsupported = $derived(trace ? unsupportedText(trace) : null);

	async function refresh() {
		const asked = subject;
		refreshed = { subject: asked, text: "Refreshing the path." };
		const result = await traceQuery.refetch();
		// The result belongs to another object once the target changed.
		refreshed = subject === asked ? { subject: asked, text: result.isError ? failure : "The path was refreshed." } : undefined;
	}
</script>

{#snippet notes()}
	{#each trace?.notes ?? [] as note (note)}<p class="text-xs text-muted-foreground">{note}</p>{/each}
{/snippet}

{#snippet objectCard(item: FluxTraceObject)}
	<div class="rounded-md border bg-background/70 p-3 text-xs">
		<h4 class="mb-2 break-words font-semibold text-muted-foreground">{objectTitle(item)}</h4>
		<dl>
			{#each item.facts as fact (fact.label)}
				<div class="grid grid-cols-[7rem_minmax(0,1fr)] gap-2 border-b py-1.5 last:border-b-0">
					<dt class="text-muted-foreground">{fact.label}</dt>
					<dd class="flex min-w-0 flex-col gap-0.5 break-words">
						<span class={["font-semibold", factFails(fact) && "text-destructive"]}>{fact.value}</span>
						{#if fact.message}<span>{fact.message}</span>{/if}
						{#if fact.evidence.recordedAt}
							<time class="text-muted-foreground" datetime={fact.evidence.recordedAt}>{formatFullTimestamp(fact.evidence.recordedAt)}</time>
						{/if}
					</dd>
				</div>
			{/each}
		</dl>
	</div>
{/snippet}

<section class="flex flex-col gap-2" aria-label={title}>
	<div class="flex flex-wrap items-center justify-between gap-2">
		<h3 class="text-xs font-semibold uppercase text-muted-foreground">{title}</h3>
		<div class="flex items-center gap-2 text-xs text-muted-foreground">
			{#if trace}<span>Read {formatFullTimestamp(trace.readAt)}</span>{/if}
			<Button type="button" variant="outline" size="sm" disabled={traceQuery.isFetching} aria-label={`Refresh ${title.toLowerCase()}`} onclick={refresh}>Refresh</Button>
		</div>
	</div>
	<p role="status" class="sr-only">{announcement}</p>
	{#if loading.active}
		{#if loading.shown}<p class="text-xs text-muted-foreground">Reading the path…</p>{/if}
	{:else}
		{#if traceQuery.isError}
			<p class="text-xs text-destructive">
				{failure}
				{messageFromError(traceQuery.error)}
			</p>
		{/if}
		{#if unsupported}<p class="text-xs">{unsupported}</p>{/if}
		{#each trace?.imagePaths ?? [] as path, index (index)}
			<div class="flex flex-col gap-2">
				<p class="text-sm font-semibold">{path.summary}</p>
				<ol class="rounded-md border bg-background/70 px-3 py-1.5 text-xs">
					{#each path.steps as step (step.kind)}
						{@const state = STEP_STATES[step.state]}
						<li class="grid grid-cols-[7rem_minmax(0,1fr)] gap-2 border-b py-1.5 last:border-b-0">
							<div class="flex flex-col items-start gap-1">
								<span class="font-semibold">{STEP_LABELS[step.kind]}</span>
								<Badge variant={toneBadgeVariant(state.tone)} class={compactToneBadgeClass(state.tone)} role="img" aria-label={`${STEP_LABELS[step.kind]}: ${state.label}`}>{state.label}</Badge>
							</div>
							<p class="break-words">{step.message}</p>
						</li>
					{/each}
				</ol>
				{#each path.objects as item (`${item.role}:${item.object.uid ?? objectName(item.object)}`)}
					{@render objectCard(item)}
				{/each}
				{#if path.pods.length > 0}
					<div class="rounded-md border bg-background/70 p-3 text-xs">
						<h4 class="mb-2 font-semibold text-muted-foreground">Pods with this image</h4>
						{#each path.pods as pod (pod.object.uid ?? objectName(pod.object))}
							<div class="flex flex-col gap-0.5 border-b py-1.5 last:border-b-0">
								<span class="break-words font-semibold">{objectName(pod.object)}</span>
								{#each pod.containers as container (container.name)}
									<span class="wrap-anywhere">{container.name}: {container.image}</span>
									<span class="wrap-anywhere text-muted-foreground">{container.reason ?? container.imageId ?? "No live digest reported"}</span>
								{/each}
							</div>
						{/each}
						{#if path.podsOmitted > 0}<p class="pt-1.5 text-muted-foreground">{path.podsOmitted} more Pods are not shown.</p>{/if}
					</div>
				{/if}
			</div>
		{/each}
		{#if trace?.notification.length}{@render notes()}{/if}
		{#each trace?.notification ?? [] as item, index (index)}
			{@render objectCard(item)}
		{/each}
		{#if trace && trace.gaps.length > 0}
			<div class="rounded-md border border-dashed p-3 text-xs">
				<h4 class="mb-1 font-semibold text-muted-foreground">Not verified</h4>
				<ul class="flex flex-col gap-1">
					{#each trace.gaps as gap, index (index)}<li class="break-words">{gap.message}</li>{/each}
				</ul>
			</div>
		{/if}
		{#if !trace?.notification.length}{@render notes()}{/if}
	{/if}
</section>
