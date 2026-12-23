<script lang="ts">
	import { createQuery } from "@tanstack/svelte-query";
	import { Badge, Button, Spinner } from "@/components/ui/svelte";
	import type { DeliveryTraceTarget } from "@/lib/delivery-types";
	import { loadingDelay } from "@/lib/loading-delay.svelte";
	import { settingsStore } from "@/lib/settings-store";
	import type { TauriClient } from "@/lib/tauri";
	import type { ResourceSummary } from "@/lib/types";
	import { deliveryTraceQuery } from "./delivery-trace-query";
	import { deliveryState, deliveryView } from "./delivery-trace";
	import { compactToneBadgeClass, toneBadgeVariant } from "./detailPresentation";

	// What holds an Application, on its Argo CD tab. It stays mounted on Details too, so moving
	// between the tabs keeps the one trace that both show.
	let {
		client,
		resource,
		target,
		kubeconfigSourceKey,
		replaced,
		shown,
		onShowDelivery,
		onInspect,
	}: {
		client: TauriClient;
		resource: ResourceSummary;
		target: DeliveryTraceTarget;
		kubeconfigSourceKey?: string;
		/** Another object now has the opened name. */
		replaced: boolean;
		shown: boolean;
		onShowDelivery: () => void;
		onInspect: (resource: ResourceSummary) => void;
	} = $props();

	const query = createQuery(() => deliveryTraceQuery(client, resource, target, kubeconfigSourceKey));
	const loading = loadingDelay(() => query.isPending);
	const trace = $derived(query.data);
	const state = $derived(trace && deliveryState(trace.state));
	const blockers = $derived(shown && trace ? deliveryView(trace, $settingsStore.timestampTimezone).blockers : []);
	const blocker = $derived(blockers[0]);
</script>

{#if shown}
	<section aria-label="Delivery status" class="flex min-w-0 flex-col items-start gap-2 rounded-md border bg-background/70 p-3 text-xs">
		<div class="flex min-h-7 w-full flex-wrap items-center gap-2">
			<h3 class="font-semibold uppercase text-muted-foreground">Delivery</h3>
			{#if state && !loading.active}<Badge variant={toneBadgeVariant(state.tone)} class={compactToneBadgeClass(state.tone)}>{state.label}</Badge>{/if}
			<Button type="button" variant="ghost" size="sm" class="ml-auto" onclick={onShowDelivery}>Show delivery</Button>
		</div>
		{#if loading.shown}
			<div class="flex items-center gap-2 text-muted-foreground"><Spinner /><span>Loading delivery</span></div>
		{:else if !loading.active}
			{#if query.isError}
				<p role="status">{trace ? "Delivery could not be refreshed. This is the last read." : "Delivery could not be read."}</p>
			{/if}
			{#if trace && target.uid && (replaced || trace.identity === "replaced")}
				<p class="max-w-full break-words">This describes the object you opened, UID {target.uid}, not the one that now has its name.</p>
			{/if}
			{#if blocker}
				<p class="font-semibold">{blocker.title}{blocker.nextEligibleAt ? ` · Next eligible ${blocker.nextEligibleAt}` : ""}</p>
				<p class="max-w-full break-words">{blocker.message}</p>
				{#if blocker.note}<p class="max-w-full break-words text-muted-foreground">{blocker.note}</p>{/if}
				{#if blockers.length > 1}<p class="text-muted-foreground">{blockers.length - 1} more under Show delivery</p>{/if}
				{#if blocker.inspect}
					{@const inspect = blocker.inspect}
					<Button type="button" variant="outline" size="sm" class="h-auto min-h-7 max-w-full whitespace-normal wrap-anywhere py-1 text-left"
						onclick={() => onInspect(inspect)}>{blocker.inspectLabel}</Button>
				{:else if blocker.inspectLabel}
					<p class="max-w-full break-words">{blocker.inspectLabel}</p>
				{/if}
			{:else if trace}
				<p class="max-w-full break-words">{trace.summary}</p>
			{/if}
		{/if}
	</section>
{/if}
