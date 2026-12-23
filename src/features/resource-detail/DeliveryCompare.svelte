<script lang="ts">
	import { onMount } from "svelte";
	import { Badge, Button } from "@/components/ui/svelte";
	import { createFiniteReadRequest } from "@/lib/finite-read-lifecycle";
	import { settingsStore } from "@/lib/settings-store";
	import { cancelBackendRequests, getDeliveryTrace, type TauriClient } from "@/lib/tauri";
	import type { DeliveryTraceTarget } from "@/lib/delivery-types";
	import type { ResourceSummary } from "@/lib/types";
	import {
		compareDelivery,
		deliverySideFailure,
		deliverySideRead,
		type DeliverySideRead,
		type DeliverySideView,
		type DeliveryStatement,
	} from "./delivery-compare";
	import DeliveryCopy from "./DeliveryCopy.svelte";
	import { deliveryTarget } from "./delivery-objects";
	import { deliveryState } from "./delivery-trace";
	import { compactToneBadgeClass, toneBadgeVariant } from "./detailPresentation";

	// One comparison of two copies. The parent mounts a new one for each Compare and destroys it when
	// the choice changes, which cancels both reads and drops any late reply.
	let {
		client,
		left,
		right,
		kubeconfigSourceKey,
		onInspect,
	}: {
		client: TauriClient;
		left: ResourceSummary;
		right: ResourceSummary;
		kubeconfigSourceKey?: string;
		onInspect: (resource: ResourceSummary) => void;
	} = $props();

	let leftRead = $state.raw<DeliverySideRead>({ kind: "loading" });
	let rightRead = $state.raw<DeliverySideRead>({ kind: "loading" });
	const targets = $derived([deliveryTarget(left, left.uid), deliveryTarget(right, right.uid)] as const);
	const comparison = $derived(targets[0] && targets[1]
		? compareDelivery({ row: left, read: leftRead }, { row: right, read: rightRead }, $settingsStore.timestampTimezone)
		: null);
	/** What changed, for a screen reader: a side that failed, then the result once both are read. */
	const announcement = $derived.by(() => {
		if (!comparison) return "";
		const { sides, images, source } = comparison;
		const failures = sides.flatMap(({ title, failure }) => failure ? [`${title}: ${failure}`] : []);
		return [...failures, ...(sides.some(({ loading }) => loading) ? [] : [images.headline, source.headline])].join(" ");
	});

	onMount(() => {
		const [leftTarget, rightTarget] = targets;
		if (!leftTarget || !rightTarget) return;
		let active = true;
		const scope = createFiniteReadRequest("compare-delivery", "compare-delivery").requestId;
		const read = (row: ResourceSummary, target: DeliveryTraceTarget, settle: (result: DeliverySideRead) => void) =>
			getDeliveryTrace(client, row.cluster, target, kubeconfigSourceKey, createFiniteReadRequest(scope, "compare-delivery"))
				.then((trace) => deliverySideRead(row, trace), deliverySideFailure)
				.then((result) => { if (active) settle(result); });
		void read(left, leftTarget, (result) => (leftRead = result));
		void read(right, rightTarget, (result) => (rightRead = result));
		return () => {
			active = false;
			void cancelBackendRequests(client, scope).catch(() => {});
		};
	});
</script>

{#snippet statement({ headline, lines }: DeliveryStatement)}
	<div class="min-w-0 space-y-1">
		<p class="break-words text-sm font-medium">{headline}</p>
		{#each lines as line, index (index)}
			<p class="break-words text-muted-foreground">{line}</p>
		{/each}
	</div>
{/snippet}

{#snippet sideCard(side: DeliverySideView)}
	<div role="group" aria-label={side.title} class="flex min-w-0 flex-col gap-2 rounded-md border p-2">
		<div class="flex flex-wrap items-center gap-2">
			<span class="min-w-0 wrap-anywhere font-medium text-foreground">{side.title}</span>
			{#if side.state}
				{@const state = deliveryState(side.state)}
				<Badge variant={toneBadgeVariant(state.tone)} class={compactToneBadgeClass(state.tone)}>{state.label}</Badge>
			{/if}
		</div>
		<div class="wrap-anywhere text-muted-foreground">
			<p>{side.object}</p>
			<p>{side.identity}</p>
		</div>
		{#if side.loading}<p class="text-muted-foreground">Reading delivery…</p>{/if}
		{#if side.failure}<p class="break-words text-destructive">{side.failure}</p>{/if}
		{#each side.notes as note, index (index)}<p class="break-words">{note}</p>{/each}
		{#each side.controllers as controller, index (index)}
			<div class="min-w-0 space-y-1 border-t pt-2">
				<p class="break-words font-semibold">{controller.title}{#if controller.badge}<span class="font-normal text-muted-foreground">{` · ${controller.badge.label}`}</span>{/if}</p>
				{#each controller.revisions as revision, revisionIndex (revisionIndex)}
					<div>
						<div class="flex items-center gap-1">
							<p class="min-w-0 wrap-anywhere"><span class="text-muted-foreground">{revision.label}:</span> <span class={revision.evidence.length > 0 ? "font-mono" : ""}>{revision.value}</span></p>
							{#if revision.copyValue}<DeliveryCopy copy={revision.copyValue} />{/if}
						</div>
						{#each revision.evidence as line, lineIndex (lineIndex)}
							<p class="break-words text-[0.6875rem] text-muted-foreground">{line}</p>
						{/each}
					</div>
				{/each}
			</div>
		{/each}
		{#each side.blockers as blocker, index (index)}
			<div role="group" aria-label={blocker.title}
				class={`flex min-w-0 flex-col items-start gap-1.5 rounded-md border p-2 ${blocker.neutral ? "bg-surface-0" : "border-destructive/30 bg-destructive/5"}`}>
				<p class="font-semibold">{blocker.title}</p>
				<p class="max-w-full break-words">{blocker.message}</p>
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
		{#if side.gaps.length > 0}
			<div role="group" aria-label="Missing evidence" class="flex flex-col gap-1 rounded-md border border-amber-500/35 bg-amber-500/5 p-2">
				<p class="font-semibold">Missing evidence</p>
				{#each side.gaps as gap, index (index)}
					<p class="break-words">{gap.reason}{gap.object ? ` · ${gap.object}` : ""} · {gap.message}</p>
				{/each}
			</div>
		{/if}
	</div>
{/snippet}

{#if comparison}
	<section aria-label="Delivery comparison" class="@container flex min-w-0 flex-col gap-3 text-xs">
		<div class="sr-only" role="status" aria-live="polite">{announcement}</div>
		{@render statement(comparison.images)}
		{@render statement(comparison.source)}
		<div class="grid gap-2 @min-[38rem]:grid-cols-2">
			{@render sideCard(comparison.sides[0])}
			{@render sideCard(comparison.sides[1])}
		</div>
	</section>
{/if}
