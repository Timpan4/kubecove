<script lang="ts">
	import { useQueryClient } from "@tanstack/svelte-query";
	import { onDestroy } from "svelte";
	import { Button } from "@/components/ui/svelte";
	import type { LogTarget, PathStateDetailTab } from "@/lib/path-state";
	import type { TauriClient } from "@/lib/tauri";
	import type { PathObject, PathRelated, ResourceSummary } from "@/lib/types";
	import { ExactObjectOpener } from "./exactObjectOpener.svelte";
	import { changeText } from "./request-path-model";

	// Each button opens one tab of one exact object, and Events and logs share one time range.
	let { client, related, cluster, kubeconfigSourceKey, formatFullTimestamp, onOpenResource }: {
		client: TauriClient;
		related: PathRelated;
		cluster: string;
		kubeconfigSourceKey?: string;
		formatFullTimestamp: (timestamp: string) => string;
		onOpenResource: (resource: ResourceSummary, tab?: PathStateDetailTab, logs?: LogTarget) => void;
	} = $props();

	const opener = new ExactObjectOpener(useQueryClient(), () => ({ client, kubeconfigSourceKey }));
	onDestroy(() => opener.dispose());

	function open(object: PathObject, tab: PathStateDetailTab) {
		const timeRange = tab === "revisions" ? undefined : related.window ?? undefined;
		void opener.open({ ...object, cluster }, (resource) => onOpenResource(resource, tab, { container: "", timeRange }));
	}
</script>

{#snippet openTab(object: PathObject, tab: PathStateDetailTab, label: string, of: string)}
	<Button type="button" variant="outline" size="xs" class="shrink-0" disabled={Boolean(opener.opening)}
		aria-label={`${of} of ${object.kind} ${object.name}`} onclick={() => open(object, tab)}>{label}</Button>
{/snippet}

<div role="group" aria-label="Rollout change, Events and logs" class="flex flex-col gap-1.5 rounded-md border p-2.5">
	<p class="font-semibold">Rollout change, Events and logs</p>
	{#if related.window}
		<p class="text-muted-foreground [overflow-wrap:anywhere]">Events and logs open from {formatFullTimestamp(related.window.start)} to {formatFullTimestamp(related.window.end)}.</p>
	{/if}
	{#if related.change}
		<div class="flex items-start justify-between gap-2">
			<span class="min-w-0 [overflow-wrap:anywhere]">{changeText(related.change, formatFullTimestamp)}</span>
			{@render openTab(related.change.workload, "revisions", "Compare revisions", "Compare revisions")}
		</div>
	{/if}
	{#each related.pods as pod (pod.uid ?? pod.name)}
		<div class="flex items-start justify-between gap-2">
			<span class="min-w-0 [overflow-wrap:anywhere]">Pod {pod.name}</span>
			<span class="flex shrink-0 gap-1">
				{@render openTab(pod, "events", "Events", "Events")}
				{@render openTab(pod, "logs", "Logs", "Logs")}
			</span>
		</div>
	{/each}
	{#if related.omitted > 0}<p class="text-muted-foreground">{related.omitted} more Pods not shown.</p>{/if}
	{#each related.gaps as gap (gap)}<p class="text-muted-foreground [overflow-wrap:anywhere]">{gap}</p>{/each}
	{#if opener.error}<p role="status" class="text-destructive">{opener.error}</p>{/if}
</div>
