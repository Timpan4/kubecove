<script lang="ts">
	import { createQuery } from "@tanstack/svelte-query";
	import { RefreshCw } from "lucide-svelte";
	import FriendlyError from "@/components/FriendlyError.svelte";
	import { Badge, Button, Spinner } from "@/components/ui/svelte";
	import type { DeliveryTraceTarget } from "@/lib/delivery-types";
	import { loadingDelay } from "@/lib/loading-delay.svelte";
	import { settingsStore } from "@/lib/settings-store";
	import type { TauriClient } from "@/lib/tauri";
	import type { ResourceSummary } from "@/lib/types";
	import DeliveryFacts from "./DeliveryFacts.svelte";
	import { deliveryTraceQuery } from "./delivery-trace-query";
	import { deliveryState, deliverySummary, deliveryView, zonedTimestamp } from "./delivery-trace";
	import { compactToneBadgeClass, toneBadgeVariant } from "./detailPresentation";

	let {
		client,
		resource,
		target,
		kubeconfigSourceKey,
		replaced,
		onInspect,
	}: {
		client: TauriClient;
		resource: ResourceSummary;
		target: DeliveryTraceTarget;
		kubeconfigSourceKey?: string;
		/** Another object now has the opened name. */
		replaced: boolean;
		onInspect: (resource: ResourceSummary) => void;
	} = $props();

	const query = createQuery(() => deliveryTraceQuery(client, resource, target, kubeconfigSourceKey));
	const loading = loadingDelay(() => query.isPending);
	const trace = $derived(query.data);
	const timezone = $derived($settingsStore.timestampTimezone);
	const view = $derived(trace && deliveryView(trace, timezone));
	const summary = $derived(trace && deliverySummary(trace));
	// Who competes explains the state, so it comes before what the controllers wait for.
	const lead = $derived(trace?.claimsConflict && target.role !== "controller" ? 1 : 0);
	const state = $derived(trace && deliveryState(trace.state));
	let refreshStatus = $state("");
	async function refresh() {
		refreshStatus = "Refreshing delivery";
		const { data, isSuccess } = await query.refetch();
		// A failure is announced by its own alert.
		refreshStatus = isSuccess ? `Delivery ${deliveryState(data.state).label}. Read ${zonedTimestamp(data.readAt, timezone)}` : "";
	}
</script>

<section aria-label="Delivery" class="@container mb-3 flex min-w-0 flex-col gap-3 rounded-md border bg-background/70 p-3 text-xs">
	<div class="flex min-h-7 flex-wrap items-center gap-2">
		<h3 class="font-semibold uppercase text-muted-foreground">Delivery</h3>
		{#if state && !loading.active}
			<Badge variant={toneBadgeVariant(state.tone)} class={compactToneBadgeClass(state.tone)}>{state.label}</Badge>
			<Button type="button" variant="ghost" size="icon-sm" class="ml-auto" aria-label="Refresh delivery"
				disabled={query.isFetching} onclick={() => void refresh()}>
				<RefreshCw />
			</Button>
		{/if}
	</div>
	<div role="status" aria-live="polite" class="sr-only">{refreshStatus}</div>
	{#if loading.active}
		{#if loading.shown}
			<div class="flex items-center gap-2 text-muted-foreground"><Spinner /><span>Loading delivery</span></div>
		{/if}
	{:else}
		{#if query.isError}
			<FriendlyError
				error={query.error}
				mode={trace ? "compact" : "full"}
				context={{ operation: "detailsLoad", fallbackTitle: trace ? "Failed to refresh delivery" : "Failed to load delivery" }}
			/>
			<div>
				<Button type="button" variant="outline" size="sm" disabled={query.isFetching} onclick={() => void refresh()}>Retry delivery</Button>
			</div>
		{/if}
		{#if trace && view}
			<p class="break-words text-sm">{summary}</p>
			{#if target.uid && (replaced || trace.identity === "replaced")}
				<p class="break-words">This describes the object you opened, UID {target.uid}, not the one that now has its name.</p>
			{/if}
			{#if trace.identity === "nameOnly"}
				<p class="text-muted-foreground">Matched by name only. No UID was available to verify this object.</p>
			{/if}
			{#if lead > 0}<DeliveryFacts section={view.sections[0]} {onInspect} />{/if}
			{#each view.blockers as blocker, index (index)}
				<div role="group" aria-label={blocker.title}
					class={`flex flex-col items-start gap-2 rounded-md border p-3 ${blocker.neutral ? "bg-surface-0" : "border-destructive/30 bg-destructive/5"}`}>
					<div class="font-semibold">{blocker.title}</div>
					<p class="min-w-0 max-w-full break-words">{blocker.message}</p>
					{#if blocker.note}<p class="max-w-full break-words text-muted-foreground">{blocker.note}</p>{/if}
					{#if blocker.nextEligibleAt}<p class="font-semibold">Next eligible {blocker.nextEligibleAt}</p>{/if}
					{#each blocker.evidence as line, lineIndex (lineIndex)}
						<p class="max-w-full break-words text-[0.6875rem] text-muted-foreground">{line}</p>
					{/each}
					{#if blocker.inspect}
						{@const inspect = blocker.inspect}
						<Button type="button" variant="outline" size="sm" class="h-auto min-h-7 max-w-full whitespace-normal wrap-anywhere py-1 text-left"
							onclick={() => onInspect(inspect)}>{blocker.inspectLabel}</Button>
					{:else if blocker.inspectLabel}
						<p class="max-w-full break-words">{blocker.inspectLabel}</p>
					{/if}
				</div>
			{/each}
			{#if view.gaps.length > 0}
				<div role="group" aria-label="Missing evidence" class="flex flex-col gap-1.5 rounded-md border border-amber-500/35 bg-amber-500/5 p-3">
					<div class="font-semibold">Missing evidence</div>
					{#each view.gaps as gap, index (index)}
						<p class="break-words"><span class="font-semibold">{gap.reason}</span>{gap.object ? ` · ${gap.object}` : ""} · {gap.message}</p>
					{/each}
				</div>
			{/if}
			{#each view.sections.slice(lead) as section, index (index)}
				<DeliveryFacts {section} {onInspect} />
			{/each}
			<p class="text-muted-foreground">Read {zonedTimestamp(trace.readAt, timezone)}</p>
		{/if}
	{/if}
</section>
