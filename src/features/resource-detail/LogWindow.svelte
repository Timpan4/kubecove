<script lang="ts">
	import { ChevronDown } from "lucide-svelte";
	import {
		Button, buttonClass, Input, Popover, PopoverContent, PopoverTrigger, SegmentedControl,
	} from "@/components/ui/svelte";
	import type { TimestampTimezone } from "@/lib/settings";
	import type { LogTimeRange } from "@/lib/types";
	import { logRangeInput, parseLogRange } from "./log-view";

	let {
		logTailLines = $bindable(200),
		logSinceSeconds = $bindable(),
		timeRange = $bindable(),
		previous,
		timezone,
	}: {
		logTailLines: number;
		logSinceSeconds?: number;
		timeRange?: LogTimeRange;
		previous: boolean;
		timezone: TimestampTimezone;
	} = $props();

	const sinceOptions = [
		{ value: "all", label: "Any time", seconds: undefined },
		{ value: "300", label: "5m", seconds: 300 },
		{ value: "900", label: "15m", seconds: 900 },
		{ value: "3600", label: "1h", seconds: 3600 },
	] as const;
	let open = $state(false);
	let draftZone = $state<TimestampTimezone>();
	let draftRange = $state.raw<LogTimeRange>();
	const editZone = $derived(open && draftZone ? draftZone : timezone);
	const zone = $derived(editZone === "utc" ? "UTC" : "local time");
	const start = $derived(timeRange ? logRangeInput(timeRange.start, timezone) : "");
	const end = $derived(timeRange ? logRangeInput(timeRange.end, timezone) : "");
	let from = $state("");
	let until = $state("");
	let invalid = $state(false);
	const rangeTitle = $derived(timeRange && (timezone === "local"
		? `${start} to ${end} (local time, end excluded)\n${timeRange.start} to ${timeRange.end} (UTC)`
		: `${start} to ${end} (UTC, end excluded)`));
	const since = $derived(sinceOptions.find((option) => option.seconds === logSinceSeconds) ?? sinceOptions[0]);
	const tail = $derived(logTailLines > 0 ? `Last ${logTailLines}` : "New only");

	function setTailLines(event: Event) {
		if (!(event.currentTarget instanceof HTMLInputElement)) return;
		if (event.currentTarget.value === "" && event.type === "input") return;
		const value = Number(event.currentTarget.value);
		const min = previous || timeRange ? 1 : 0;
		logTailLines = Math.min(1000, Math.max(min, Math.floor(value) || min));
		event.currentTarget.value = String(logTailLines);
	}

	function setOpen(next: boolean) {
		// The timeline can set a range too.
		if (next && (draftZone !== timezone || draftRange !== timeRange)) {
			draftZone = timezone;
			draftRange = timeRange;
			from = start;
			until = end;
			invalid = false;
		}
		open = next;
	}

	function applyRange() {
		const range = parseLogRange(from, until, editZone, timeRange);
		invalid = !range;
		if (!range) return;
		timeRange = range;
		logSinceSeconds = undefined;
		if (!logTailLines) logTailLines = 200;
		open = false;
	}
</script>

<Popover bind:open={() => open, setOpen}>
	<PopoverTrigger
		type="button"
		class={buttonClass({ variant: "outline", className: "shrink-0 font-normal" })}
		aria-label="Log tail and time window"
		title={rangeTitle}
	>
		{tail} · {timeRange ? "Custom" : since.label}
		<ChevronDown data-icon="inline-end" />
	</PopoverTrigger>
	<PopoverContent align="end" class="flex w-72 flex-col gap-2.5 p-3 text-xs">
		<label class="flex items-center justify-between gap-3 text-muted-foreground">
			Tail lines
			<Input
				class="h-7 w-24 text-xs"
				type="number"
				min={previous || timeRange ? 1 : 0}
				max="1000"
				value={String(logTailLines)}
				oninput={setTailLines}
				onblur={setTailLines}
				aria-label="Tail log lines"
			/>
		</label>
		<div class="flex items-center justify-between gap-3 text-muted-foreground">
			Since
			<SegmentedControl
				value={timeRange ? "custom" : since.value}
				options={sinceOptions.map((option) => ({
					value: option.value,
					label: option.value === "all" ? "Any" : option.label,
				}))}
				onChange={(value) => {
					timeRange = undefined;
					from = "";
					until = "";
					invalid = false;
					logSinceSeconds = sinceOptions.find((option) => option.value === value)?.seconds;
				}}
				ariaLabel="Log since window"
			/>
		</div>
		<p class="text-muted-foreground">Custom range ({zone}) within tail · end excluded</p>
		<label class="flex items-center justify-between gap-3">
			From
			<Input class="h-7 w-48 text-xs" aria-label="Log start {zone}" placeholder="YYYY-MM-DD HH:mm:ss" bind:value={from} />
		</label>
		<label class="flex items-center justify-between gap-3">
			Until
			<Input class="h-7 w-48 text-xs" aria-label="Log end {zone}" placeholder="YYYY-MM-DD HH:mm:ss" bind:value={until} />
		</label>
		{#if invalid}
			<p role="alert" class="text-destructive">{editZone === "utc"
				? "Enter valid UTC times with start before end."
				: "Enter valid, unambiguous local times with start before end."}</p>
		{/if}
		<Button variant="outline" onclick={applyRange}>Apply range</Button>
	</PopoverContent>
</Popover>
