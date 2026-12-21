<script lang="ts">
	import { createQuery } from "@tanstack/svelte-query";
	import EventTarget from "./EventTarget.svelte";
	import FriendlyError from "@/components/FriendlyError.svelte";
	import TimestampText from "@/components/TimestampText.svelte";
	import { Badge, Button, Input, Spinner } from "@/components/ui/svelte";
	import { finiteRead } from "@/lib/finite-read-lifecycle";
	import { createTauriClient, listWorkspaceEvents } from "@/lib/tauri";
	import type { WorkspaceReadContext } from "@/lib/workspaceReadContext";

	let { workspaceReadContext, namespace, onBack, onInspect }: {
		workspaceReadContext: WorkspaceReadContext;
		namespace?: string;
		onBack: () => void;
		onInspect: (row: import("@/lib/types").ResourceSummary) => void;
	} = $props();

	const client = createTauriClient();
	const events = createQuery(() => {
		const { workspaceId, clusterContext, kubeconfigSourceKey, sourceReady, sourceError } = workspaceReadContext;
		const scope = namespace;
		return {
			...finiteRead({
				queryKey: ["workspace-events", workspaceId, clusterContext, kubeconfigSourceKey, scope],
				label: "workspace.events",
				read: (request) => listWorkspaceEvents(client, clusterContext, scope, kubeconfigSourceKey, request),
			}),
			enabled: sourceReady && !sourceError && Boolean(clusterContext),
			retry: false,
		};
	});

	let active = $state("");
	let severity = $state("All");
	let reason = $state("");
	let search = $state("");
	const failure = $derived(workspaceReadContext.sourceError || events.error);
	const rows = $derived.by(() => {
		const needle = search.trim().toLowerCase();
		const matchReason = reason.trim().toLowerCase();
		return events.data?.items.filter(({ event, cluster, apiVersion, kind, namespace, name, uid }) =>
			(severity === "All" || event.eventType === severity) &&
			event.reason.toLowerCase().includes(matchReason) &&
			(!needle || [event.message, event.reason, event.source, event.namespace, cluster, apiVersion, kind, namespace, name, uid]
				.some(value => value?.toLowerCase().includes(needle)))
		) ?? [];
	});
</script>

<section class="flex min-w-0 flex-col gap-3 text-sm" aria-label="Workspace events">
	<div class="flex flex-wrap items-center justify-between gap-2">
		<Button size="sm" variant="outline" onclick={onBack}>Back to namespaces</Button>
		<Button size="sm" variant="outline" disabled={events.isFetching || !workspaceReadContext.sourceReady || Boolean(workspaceReadContext.sourceError)}
			onclick={() => events.refetch()}>Refresh events</Button>
	</div>
	<h2 class="break-all font-medium">
		{namespace ? `Events in ${namespace}` : "Cluster Events"}
		<span class="text-muted-foreground"> · {workspaceReadContext.clusterContext}</span>
	</h2>
	<div class="flex flex-wrap items-center gap-2">
		{#each ["All", "Normal", "Warning"] as option (option)}
			<Button size="sm" variant={severity === option ? "secondary" : "outline"}
				aria-pressed={severity === option} onclick={() => severity = option}>{option}</Button>
		{/each}
		<div class="min-w-36 flex-1">
			<Input aria-label="Filter by reason" placeholder="Filter by reason" bind:value={reason} />
		</div>
		<div class="min-w-40 flex-2">
			<Input aria-label="Search events" placeholder="Search events" bind:value={search} />
		</div>
	</div>
	{#if failure}
		<FriendlyError error={failure} context={{ operation: "resourcesLoad", fallbackTitle: "Failed to load events" }} />
	{:else if !workspaceReadContext.sourceReady || events.isPending || events.isFetching}
		<div role="status" class="flex items-center gap-2"><Spinner /> Loading events</div>
	{:else}
		{#if events.data?.partial}
			<p role="status" class="text-muted-foreground">Partial results. Some events are missing.</p>
		{/if}
		<ul class="divide-y border-y">
			{#each rows as row}
				{@const event = row.event}
				<li class="flex flex-col gap-1 py-3 wrap-anywhere">
					<div class="flex flex-wrap items-center gap-2">
						<Badge variant={event.eventType === "Warning" ? "destructive" : "outline"}>{event.eventType}</Badge>
						<strong class="font-medium">{event.reason}</strong>
						<span class="text-xs tabular-nums">Count {event.count}</span>
						<span class="ms-auto text-xs text-muted-foreground">
							<TimestampText value={event.lastSeenAt} fallback={event.lastSeen} precision="second" />
						</span>
					</div>
					<p class="max-w-[80ch] whitespace-pre-wrap">{event.message}</p>
					<p class="text-xs">{row.cluster} · {row.apiVersion || "Unknown API version"} · {row.namespace ? `${row.namespace}/` : ""}{row.kind || "Unknown kind"}/{row.name || "Unknown name"}</p>
					<p class="text-xs text-muted-foreground">
						Source {event.source || "unknown"} · Event namespace {event.namespace || "unknown"} · UID {row.uid || "unknown"}
					</p>
					{#key row}<EventTarget bind:active item={row} {client} scope={workspaceReadContext} {onInspect} />{/key}
				</li>
			{:else}
				<li class="py-4 text-muted-foreground">{events.data?.items.length ? "No events match these filters." : "No events found."}</li>
			{/each}
		</ul>
	{/if}
</section>
