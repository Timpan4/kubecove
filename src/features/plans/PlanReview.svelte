<script lang="ts">
	import { Button } from "@/components/ui/svelte";
	import type { PlanFailurePolicy, PlanPreview } from "@/lib/plans-types";
	import PlanItemRow from "./PlanItemRow.svelte";
	import { confirmLabel, dataLoss, isDestructive, leavesOut, planScope, reviewSummary } from "./plan-model";

	let {
		preview,
		busy = false,
		error = null,
		onConfirm,
		onCancel,
		onReviewAgain,
		onFailureChange,
	}: {
		preview: PlanPreview;
		/** The confirmation was sent. Nothing can be pressed until it is answered. */
		busy?: boolean;
		error?: string | null;
		onConfirm: () => void;
		onCancel: () => void;
		onReviewAgain?: () => void;
		/** Reads a new review with the other policy. Without it the policy is only stated. */
		onFailureChange?: (policy: PlanFailurePolicy) => void;
	} = $props();

	const loss = $derived(dataLoss(preview));
	const policies = [["stop", "Stop"], ["continue", "Continue"]] as const;
	const confirmable = $derived(preview.reviewId !== undefined);
	const several = $derived(preview.items.length > 1);
</script>

<div class="flex min-w-0 flex-col gap-3">
	<dl class="grid min-w-0 gap-1 rounded-md border bg-background/50 p-3 font-mono text-xs sm:grid-cols-2" data-plan-scope>
		<div class="wrap-anywhere"><dt class="inline">Context:</dt> <dd class="inline">{preview.clusterContext}</dd></div>
		<div title={preview.inputDigest}><dt class="inline">Input digest:</dt> <dd class="inline">{preview.inputDigest.slice(0, 12)}</dd></div>
		<div class="sm:col-span-2 wrap-anywhere"><dt class="inline">Scope:</dt> <dd class="inline">{planScope(preview.items)}</dd></div>
		<div class="sm:col-span-2"><dt class="inline">Objects:</dt> <dd class="inline">{reviewSummary(preview) || "none"}</dd></div>
	</dl>
	{#if preview.notices.length}
		<ul class="flex flex-col gap-1 rounded-md border border-amber-500/35 bg-amber-500/5 p-3 text-xs" aria-label="Plan notices">
			{#each preview.notices as notice, index (index)}<li class="wrap-anywhere">{notice}</li>{/each}
		</ul>
	{/if}
	<ol class="divide-y rounded-md border bg-background/70 px-3" aria-label="Plan objects">
		{#each preview.items as item (item.id)}<PlanItemRow {item} />{/each}
	</ol>
	{#if several && confirmable && !onFailureChange}
		<p class="text-xs text-muted-foreground">{preview.onFailure === "stop" ? "This Plan stops at the first failure." : "This Plan continues after a failure. An unconfirmed result always stops the rest."}</p>
	{:else if several && confirmable}
		<div class="flex flex-wrap items-center gap-2 text-xs">
			<span class="text-muted-foreground">If an object fails</span>
			<div role="group" aria-label="If an object fails" class="inline-flex items-center rounded-md border bg-background p-0.5">
				{#each policies as [policy, label] (policy)}
					<Button type="button" size="sm" variant={preview.onFailure === policy ? "secondary" : "ghost"} class="h-6 rounded-sm px-2 text-xs"
						aria-pressed={preview.onFailure === policy} disabled={busy}
						onclick={() => { if (preview.onFailure !== policy) onFailureChange?.(policy); }}>{label}</Button>
				{/each}
			</div>
			<span class="text-muted-foreground">An unconfirmed result always stops the rest.</span>
		</div>
	{/if}
	<div class="sticky -bottom-6 -mx-6 -mb-6 flex flex-col gap-3 border-t bg-surface-2 px-6 py-4">
		{#if preview.blockedReason}
			<p role="status" class="wrap-anywhere rounded-md border border-amber-500/35 bg-amber-500/5 p-3 text-xs">{preview.blockedReason}</p>
		{/if}
		{#if error}
			<p role="alert" class="wrap-anywhere rounded-md border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive">{error}</p>
		{/if}
		{#if confirmable}
			<p class="text-xs text-muted-foreground">
				{leavesOut(preview) ? "Only ready objects are sent. " : ""}{several ? "Objects change one by one. If one fails, earlier changes stay." : "The object is checked again right before it changes."}
			</p>
			{#if loss}<p class="wrap-anywhere text-xs font-medium text-amber-700 dark:text-amber-300" data-plan-data-loss>{loss}</p>{/if}
		{/if}
		<div class="flex flex-wrap items-center justify-end gap-2">
			<Button type="button" variant="outline" disabled={busy} onclick={onCancel}>Cancel</Button>
			{#if confirmable}
				<Button type="button" variant={isDestructive(preview) ? "destructive" : "default"} disabled={busy} onclick={onConfirm}>{busy ? "Starting" : confirmLabel(preview)}</Button>
			{:else if onReviewAgain}
				<Button type="button" onclick={onReviewAgain}>Review again</Button>
			{/if}
		</div>
	</div>
</div>
