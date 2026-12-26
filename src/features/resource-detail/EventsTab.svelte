<script lang="ts">
	import EventRow from "./EventRow.svelte";
	import { Search } from "lucide-svelte";
	import { untrack } from "svelte";
	import FriendlyError from "@/components/FriendlyError.svelte";
	import {
		Button,
		Empty,
		EmptyDescription,
		EmptyHeader,
		EmptyTitle,
		Input,
		SegmentedControl,
		Spinner,
		TabsContent,
	} from "@/components/ui/svelte";
	import { loadingDelay } from "@/lib/loading-delay.svelte";
	import type { LogTimeRange, ResourceEventSummary } from "@/lib/types";
	import {
		buildEventSummary,
		EVENT_TYPE_FILTER_OPTIONS,
		filterResourceEvents,
		type EventTypeFilter,
	} from "./eventsTabModel";

	type EventsQueryState = {
		isPending: boolean;
		isLoadingError: boolean;
		error?: unknown;
	};

	let {
		eventsQuery,
		sortedEvents,
		formatEventExactTime,
		formatEventCompactTime,
		timeRange,
		formatFullTimestamp,
	}: {
		eventsQuery: EventsQueryState;
		sortedEvents: ResourceEventSummary[];
		formatEventExactTime: (event: ResourceEventSummary) => string;
		formatEventCompactTime: (event: ResourceEventSummary) => string;
		/** The time that the control which opened this tab asked for. */
		timeRange?: LogTimeRange;
		formatFullTimestamp: (timestamp: string) => string;
	} = $props();
	const loading = loadingDelay(() => eventsQuery.isPending);

	let eventSearch = $state("");
	let eventTypeFilter = $state<EventTypeFilter>("all");
	let range = $state.raw(untrack(() => timeRange));
	const outside = $derived(range ? sortedEvents.length - filterResourceEvents(sortedEvents, "all", "", range).length : 0);

	const eventSummary = $derived(buildEventSummary(sortedEvents));
	const visibleEvents = $derived(
		filterResourceEvents(sortedEvents, eventTypeFilter, eventSearch, range),
	);

	function sourceLabel(event: ResourceEventSummary): string {
		return event.source.trim() || "unknown";
	}

	function eventAgeLabel(event: ResourceEventSummary): string {
		const value = event.lastSeen.trim();
		if (!value) return "-";
		return value.endsWith("ago") ? value : `${value} ago`;
	}

	function eventKey(event: ResourceEventSummary, index: number): string {
		return `${index}:${event.eventType}:${event.reason}:${event.lastSeenAt ?? event.lastSeen}:${event.source}:${event.message}`;
	}
</script>

<TabsContent value="events">
	{#if loading.active}
		{#if loading.shown}
			<div class="flex min-h-32 items-center justify-center gap-2 text-muted-foreground">
				<Spinner />
				<span>Loading events</span>
			</div>
		{/if}
	{:else if eventsQuery.isLoadingError}
		<FriendlyError
			mode="compact"
			error={eventsQuery.error}
			context={{ operation: "eventsLoad", fallbackTitle: "Failed to load events", partial: true }}
		/>
	{:else if sortedEvents.length === 0}
		<Empty class="min-h-32 border border-dashed">
			<EmptyHeader>
				<EmptyTitle>No events</EmptyTitle>
				<EmptyDescription>No Kubernetes events returned for this resource.</EmptyDescription>
			</EmptyHeader>
		</Empty>
	{:else}
		<div class="flex min-w-0 flex-col gap-3">
			<div class="flex flex-wrap gap-x-4 gap-y-1 text-xs tabular-nums text-muted-foreground">
				<span title={eventSummary.latestEvent ? `Latest: ${eventSummary.latestEvent.reason} · ${formatEventExactTime(eventSummary.latestEvent)}` : undefined}><span>Total</span> {eventSummary.total} events</span>
				<span><span>Warnings</span> <strong class:warning={eventSummary.warningCount > 0}>{eventSummary.warningCount}</strong></span>
				<span><span>Sources</span> {eventSummary.sourceCount}</span>
				<span class="wrap-anywhere"><span>Namespace</span> {eventSummary.namespaceLabel}</span>
			</div>
			<div class="flex min-w-0 flex-col items-start gap-2">
				<div class="relative w-full min-w-0">
					<Search
						class="pointer-events-none absolute left-2 top-1/2 size-3.5 -translate-y-1/2 text-muted-foreground"
					/>
					<Input
						class="h-7 pl-7 text-xs"
						bind:value={eventSearch}
						placeholder="Filter message, reason, source..."
						aria-label="Filter resource events"
					/>
				</div>
				<SegmentedControl
					value={eventTypeFilter}
					options={EVENT_TYPE_FILTER_OPTIONS}
					onChange={(value) => (eventTypeFilter = value)}
					ariaLabel="Filter events by type"
				/>
			</div>

			{#if range}
				<div class="flex min-w-0 flex-wrap items-center justify-between gap-2 rounded-md border bg-evidence p-2 text-xs">
					<div class="min-w-0 wrap-anywhere">
						<p>Events from {formatFullTimestamp(range.start)} to {formatFullTimestamp(range.end)}.</p>
						<p class="text-muted-foreground">{outside} of {sortedEvents.length} events are outside this time.</p>
					</div>
					<Button variant="outline" size="xs" onclick={() => (range = undefined)}>Show all events</Button>
				</div>
			{/if}

			{#if visibleEvents.length === 0}
				<Empty class="min-h-28 border border-dashed">
					<EmptyHeader>
						<EmptyTitle>No matching events</EmptyTitle>
						<EmptyDescription>Adjust the search text{range ? ", time" : ""} or event type filter.</EmptyDescription>
					</EmptyHeader>
				</Empty>
			{:else}
				<div class="min-w-0">
					{#each visibleEvents as event, index (eventKey(event, index))}
						<EventRow
							{event}
							source={sourceLabel(event)}
							age={eventAgeLabel(event)}
							exact={formatEventExactTime(event)}
							time={formatEventCompactTime(event)}
						/>
					{/each}
				</div>
			{/if}
		</div>
	{/if}
</TabsContent>

<style>
	.warning { color: var(--kc-warning); }
</style>
