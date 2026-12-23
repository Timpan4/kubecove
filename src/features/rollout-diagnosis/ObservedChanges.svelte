<script lang="ts">
	import { ChevronRight } from "lucide-svelte";
	import { formatExactTimestamp } from "@/components/timestamp-format";
	import { settingsStore } from "@/lib/settings-store";
	import {
		droppedText,
		entryText,
		entryTimes,
		HISTORY_NOTE,
		NOT_IN_LATEST_READ,
		unobservedText,
		UNWATCHED,
		type HistoryEntry,
		type HistoryView,
	} from "./history";
	import { objectIdentity, objectLabel } from "./presentation";

	let {
		view,
		healthy,
		unobservedPods,
	}: {
		view: HistoryView;
		/** The summary of a rollout that is healthy now. */
		healthy: string | null;
		unobservedPods: number;
	} = $props();

	const totalId = $props.id();
	let open = $state(false);
	const latestObject = $derived.by(() => {
		const { latest } = view;
		if (!latest || !("objectKey" in latest)) return null;
		return view.groups.find((group) => group.key === latest.objectKey)?.object ?? null;
	});

	function time(value: number | string): string {
		return formatExactTimestamp(new Date(value).toISOString(), $settingsStore.timestampTimezone, "second") ?? String(value);
	}
</script>

{#snippet row(entry: HistoryEntry)}
	<li class="min-w-0">
		<p class="break-words">{entryText(entry)}</p>
		{#if entry.kind === "change" && entry.unwatchedSince !== null}<p class="font-medium">{UNWATCHED}</p>{/if}
		<p class="flex flex-wrap gap-x-3 text-[0.6875rem] text-muted-foreground">
			{#each entryTimes(entry, time) as value (value)}<span>{value}</span>{/each}
		</p>
	</li>
{/snippet}

<section class="mb-3 min-w-0 rounded-md border bg-background/70 px-3 py-2 text-xs" aria-label="Observed changes">
	<button
		type="button"
		class="flex w-full min-w-0 items-center gap-2 text-left"
		aria-label={open ? "Hide observed changes" : "Show observed changes"}
		aria-describedby={totalId}
		aria-expanded={open}
		onclick={() => (open = !open)}
	>
		<ChevronRight class={`size-3.5 shrink-0 text-muted-foreground ${open ? "rotate-90" : ""}`} aria-hidden="true" />
		<span class="font-semibold uppercase text-muted-foreground">Observed changes</span>
		<span id={totalId} class="text-muted-foreground">{view.total}</span>
	</button>
	{#if healthy}<p class="mt-1 break-words">Now: {healthy}</p>{/if}
	{#if !open && view.latest}
		<p class="mt-1 truncate text-muted-foreground">
			Latest: {latestObject ? `${objectLabel(latestObject)}, ` : ""}{entryText(view.latest)}
		</p>
	{/if}
	{#if open}
		<div class="mt-2 flex min-w-0 flex-col gap-3">
			<p class="text-muted-foreground">{HISTORY_NOTE}</p>
			{#each view.groups as group (group.key)}
				<div class="min-w-0">
					<div class="truncate font-semibold" title={objectIdentity(group.object)}>{objectLabel(group.object)}</div>
					{#if !group.current}<p class="font-medium">{NOT_IN_LATEST_READ}</p>{/if}
					<p class="truncate text-[0.6875rem] text-muted-foreground">UID {group.object.uid}</p>
					<ul class="mt-1 flex flex-col gap-2">{#each group.entries as entry (entry.id)}{@render row(entry)}{/each}</ul>
				</div>
			{/each}
			{#if view.watching.length > 0}
				<div class="min-w-0">
					<div class="font-semibold">Gaps and sources</div>
					<ul class="mt-1 flex flex-col gap-2">{#each view.watching as entry (entry.id)}{@render row(entry)}{/each}</ul>
				</div>
			{/if}
			{#if view.dropped}<p class="break-words">{droppedText(view.dropped)} Last dropped: {time(view.dropped.through)}.</p>{/if}
			{#if unobservedPods > 0}<p>{unobservedText(unobservedPods)}</p>{/if}
		</div>
	{/if}
</section>
