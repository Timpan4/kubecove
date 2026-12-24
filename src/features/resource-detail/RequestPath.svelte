<script lang="ts">
	import { createQuery } from "@tanstack/svelte-query";
	import { RefreshCw } from "lucide-svelte";
	import { Badge, Button } from "@/components/ui/svelte";
	import { messageFromError } from "@/lib/error-redaction";
	import { finiteRead } from "@/lib/finite-read-lifecycle";
	import { loadingDelay } from "@/lib/loading-delay.svelte";
	import type { LogTarget, PathStateDetailTab } from "@/lib/path-state";
	import { queryKeys } from "@/lib/queryKeys";
	import { getRequestPath, type TauriClient } from "@/lib/tauri";
	import type { PathFinding, PathObject, ResourceSummary } from "@/lib/types";
	import { compactToneBadgeClass, incidentToneClass, toneBadgeVariant } from "./detailPresentation";
	import RequestPathRelated from "./RequestPathRelated.svelte";
	import { pathObjectResource, SEVERITY, unexplainedFindings } from "./request-path-model";

	let { client, resource, kubeconfigSourceKey, active, formatFullTimestamp, onOpenResource }: {
		client: TauriClient;
		resource: ResourceSummary;
		kubeconfigSourceKey?: string;
		active: boolean;
		formatFullTimestamp: (timestamp: string) => string;
		onOpenResource?: (resource: ResourceSummary, tab?: PathStateDetailTab, logs?: LogTarget) => void;
	} = $props();

	const query = createQuery(() => {
		const source = kubeconfigSourceKey;
		const target = resource;
		return {
			...finiteRead({
				queryKey: queryKeys.requestPath(target, source),
				label: "detail.requestPath",
				read: (cancellable) => getRequestPath(client, target, source, cancellable),
			}),
			enabled: active,
			retry: false,
			staleTime: 0,
		};
	});
	const loading = loadingDelay(() => query.isPending);
	const path = $derived(query.data);

	const open = (object: PathObject) => onOpenResource?.(pathObjectResource(object, resource.cluster));
</script>

{#snippet findingCard(finding: PathFinding)}
	{@const severity = SEVERITY[finding.severity]}
	{@const next = finding.next}
	<div class={`flex flex-col items-start gap-1.5 rounded-md border border-l-4 px-2.5 py-1.5 text-xs ${incidentToneClass(severity.tone)}`}>
		<Badge variant={toneBadgeVariant(severity.tone)} class={compactToneBadgeClass(severity.tone)}>{severity.label}</Badge>
		<p class="max-w-full leading-snug [overflow-wrap:anywhere]">{finding.message}</p>
		{#if next && onOpenResource}
			<Button type="button" variant="outline" size="sm" class="max-w-full" onclick={() => open(next)}>
				<span class="truncate">Open {next.kind} {next.name}</span>
			</Button>
		{/if}
	</div>
{/snippet}

<section class="flex flex-col gap-3 rounded-md border bg-background/70 p-3 text-xs" aria-label="Configured path" aria-busy={query.isFetching}>
	<div class="flex items-center justify-between gap-2">
		<h3 class="font-semibold uppercase text-muted-foreground">Configured path</h3>
		<Button type="button" variant="ghost" size="icon-sm" aria-label="Refresh configured path" disabled={query.isFetching} onclick={() => query.refetch()}>
			<RefreshCw />
		</Button>
	</div>
	{#if loading.active}
		{#if loading.shown}<p class="text-muted-foreground">Following the configured path…</p>{/if}
	{:else if !path}
		<p class="text-destructive [overflow-wrap:anywhere]">Could not follow the configured path: {messageFromError(query.error)}</p>
	{:else}
		{#if query.isError}
			<p class="text-destructive">Could not refresh the path. Showing the last successful read.</p>
		{/if}
		{#if path.kind === "Ingress"}
			{#each path.routes as route, index (index)}
				<div role="group" aria-label={route.label} class="flex flex-col gap-1.5 rounded-md border p-2.5">
					<div class="font-semibold [overflow-wrap:anywhere]">{route.label}</div>
					<div class="text-muted-foreground [overflow-wrap:anywhere]">{route.backend}</div>
					{#if route.finding}{@render findingCard(route.finding)}{/if}
					{#if route.clear}<p class="[overflow-wrap:anywhere]">{route.clear}</p>{/if}
				</div>
			{:else}
				<p class="text-muted-foreground">This Ingress declares no routes.</p>
			{/each}
			{#if path.omittedRoutes > 0}<p class="text-muted-foreground">{path.omittedRoutes} more routes are not shown.</p>{/if}
		{/if}
		{#each path.services as item (item.service.name)}
			<div class="flex flex-col gap-2" class:border-t={path.kind === "Ingress"} class:pt-3={path.kind === "Ingress"}>
				{#if path.kind === "Ingress" && onOpenResource}
					<Button type="button" variant="outline" size="sm" class="max-w-full self-start" onclick={() => open(item.service)}>
						<span class="truncate">Open Service {item.service.name}</span>
					</Button>
				{/if}
				<!-- Each route of an Ingress already states its own outcome. -->
				<p class="font-semibold [overflow-wrap:anywhere]">{path.kind === "Ingress" ? `Service ${item.service.namespace}/${item.service.name}` : item.summary}</p>
				{#if item.note}<p class="text-muted-foreground [overflow-wrap:anywhere]">{item.note}</p>{/if}
				<!-- A route of this Service above already explains its break. -->
				{#each unexplainedFindings(path, item) as finding, index (index)}
					{@render findingCard(finding)}
				{/each}
				{#if item.related && onOpenResource}
					<RequestPathRelated {client} related={item.related} cluster={path.clusterContext} {kubeconfigSourceKey} {formatFullTimestamp} {onOpenResource} />
				{/if}
				<dl>
					{#each item.steps as step (step.label)}
						<div class="grid grid-cols-[7rem_minmax(0,1fr)] gap-2 border-b py-1.5 last:border-b-0">
							<dt class="break-words text-muted-foreground">{step.label}</dt>
							<dd class="min-w-0">
								<div class="font-semibold [overflow-wrap:anywhere]">{step.value}</div>
								{#each step.objects as object (object.uid ?? object.name)}
									<div class="mt-1 [overflow-wrap:anywhere]">
										{#if onOpenResource}
											<Button type="button" variant="link" class="h-auto max-w-full whitespace-normal p-0 text-left text-xs text-foreground underline decoration-muted-foreground/40 hover:decoration-foreground" aria-label={`${object.kind} ${object.name}`} onclick={() => open(object)}>{object.name}</Button>
										{:else}
											<span>{object.name}</span>
										{/if}
										{#if object.detail}<div class="text-muted-foreground">{object.detail}</div>{/if}
									</div>
								{/each}
								{#if step.omitted > 0}<div class="mt-1 text-muted-foreground">{step.omitted} more not shown.</div>{/if}
							</dd>
						</div>
					{/each}
				</dl>
			</div>
		{/each}
		{#if path.omittedServices > 0}<p class="text-muted-foreground">{path.omittedServices} more Services are not followed.</p>{/if}
		<p class="text-muted-foreground">Configured routing and observed endpoint state. KubeCove does not send or observe requests.</p>
		<p class="text-muted-foreground">Read at {formatFullTimestamp(path.readAt)}</p>
	{/if}
</section>
