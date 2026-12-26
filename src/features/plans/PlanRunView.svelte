<script lang="ts">
	import { Badge, Button, Spinner } from "@/components/ui/svelte";
	import { STATUS_BADGE_STYLES } from "@/components/status-badge-styles";
	import TimestampText from "@/components/TimestampText.svelte";
	import type { PlanRun } from "@/lib/plans-types";
	import { isActiveRun, itemTitle, lostRunItems, OUTCOME_STATES, planScope, runSummary } from "./plan-model";

	let {
		run,
		lost = false,
		error = null,
		stopping = false,
		paused = false,
		onStop,
		onCheck,
		onClose,
	}: {
		run: PlanRun;
		/** The backend no longer has the run. Its open objects then count as unconfirmed. */
		lost?: boolean;
		error?: string | null;
		/** A stop was sent and not answered yet. */
		stopping?: boolean;
		/** Reading ended after several failures. `onCheck` reads again. */
		paused?: boolean;
		onStop?: () => void;
		onCheck?: () => void;
		onClose?: () => void;
	} = $props();

	const active = $derived(!lost && isActiveRun(run));
	const items = $derived(lost ? lostRunItems(run.items) : run.items);
	const summary = $derived(runSummary(run, items, lost));
	const badge = $derived(STATUS_BADGE_STYLES[summary.tone]);
	const applied = $derived(items.some(({ state }) => state === "applied"));
	const unconfirmed = $derived(items.some(({ state }) => state === "unconfirmed"));
</script>

<div class="flex min-w-0 flex-col gap-3" data-plan-run>
	<div class="flex flex-wrap items-center gap-2 text-xs" role="status">
		<Badge variant={badge.variant} class={badge.className}>{summary.title}</Badge>
		{#if active && !paused}<Spinner class="size-3.5" />{/if}
		<span data-plan-counts>{summary.counts}</span>
	</div>
	<dl class="grid min-w-0 gap-1 rounded-md border bg-background/50 p-3 font-mono text-xs sm:grid-cols-2">
		<div class="wrap-anywhere"><dt class="inline">Context:</dt> <dd class="inline">{run.clusterContext}</dd></div>
		<div title={run.inputDigest}><dt class="inline">Input digest:</dt> <dd class="inline">{run.inputDigest.slice(0, 12)}</dd></div>
		<div class="sm:col-span-2 wrap-anywhere"><dt class="inline">Scope:</dt> <dd class="inline">{planScope(items)}</dd></div>
		<div><dt class="inline">Started:</dt> <dd class="inline"><TimestampText value={run.startedAt} precision="second" /></dd></div>
		{#if run.finishedAt}<div><dt class="inline">Ended:</dt> <dd class="inline"><TimestampText value={run.finishedAt} precision="second" /></dd></div>{/if}
	</dl>
	<ol class="divide-y rounded-md border bg-background/70 px-3" aria-label="Plan results">
		{#each items as item (item.id)}
			{@const state = OUTCOME_STATES[item.state]}
			{@const style = STATUS_BADGE_STYLES[state.tone]}
			<li class="min-w-0 py-2.5 text-xs" aria-label={itemTitle(item)}>
				<div class="flex flex-wrap items-start justify-between gap-2">
					<span class="min-w-0 flex-1 wrap-anywhere text-sm font-medium" data-plan-item-title>{itemTitle(item)}</span>
					<Badge variant={style.variant} class={style.className}>{state.label}</Badge>
				</div>
				{#if item.message}<p class="mt-1 wrap-anywhere text-muted-foreground" data-plan-item-message>{item.message}</p>{/if}
			</li>
		{/each}
	</ol>
	<div class="sticky -bottom-6 -mx-6 -mb-6 flex flex-col gap-3 border-t bg-surface-2 px-6 py-4">
		{#if error}
			<p role="alert" class="wrap-anywhere rounded-md border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive">{error}</p>
		{/if}
		{#if unconfirmed && !lost}
			<p class="text-xs">An unconfirmed object may or may not have changed. KubeCove does not send it again. Check it before you start a new review.</p>
		{/if}
		{#if applied}
			<p class="text-xs text-muted-foreground">Applied means that Kubernetes accepted the change. It does not show that a workload is healthy.</p>
		{/if}
		{#if active && onStop}<p class="text-xs text-muted-foreground">Hide keeps the run going. Stop finishes the current object and skips the rest.</p>{/if}
		<div class="flex flex-wrap items-center justify-end gap-2">
			{#if active && onStop}
				<Button type="button" variant="outline" disabled={stopping || run.state === "stopping"} onclick={onStop}>{stopping || run.state === "stopping" ? "Stopping" : "Stop after this object"}</Button>
			{/if}
			{#if paused && onCheck}<Button type="button" variant="outline" onclick={onCheck}>Check again</Button>{/if}
			{#if onClose}<Button type="button" onclick={onClose}>{active ? "Hide" : "Close"}</Button>{/if}
		</div>
	</div>
</div>
