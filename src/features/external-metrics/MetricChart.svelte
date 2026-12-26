<script lang="ts">
	import { formatExactTimestamp } from "@/components/timestamp-format";
	import type { MetricHistoryResult, MetricWindow } from "@/lib/external-metrics-types";
	import { settingsStore } from "@/lib/settings-store";
	import { boundTexts, CHART, COVERAGE, formatMetric, METRICS, metricChart, sampleText, seriesName, stepForKey } from "./history";

	let { result, window, colors }: { result: MetricHistoryResult; window: MetricWindow; colors: ReadonlyMap<string, string> } = $props();

	const chart = $derived(metricChart(result));
	const last = $derived(result.series.reduce((most, { points }) => Math.max(most, points.length - 1), 0));
	/** The step being read. Without one the list shows each last sample. */
	let step = $state<number | null>(null);
	const read = $derived(step === null ? null : Math.min(step, last));
	const time = (seconds: number) => formatExactTimestamp(new Date(seconds * 1000).toISOString(), $settingsStore.timestampTimezone) ?? "";
	const readTime = $derived(read === null ? null : time(window.start + read * window.stepSeconds));
	const spoken = $derived(result.series.map((series) => `${seriesName(series)} ${sampleText(series, result.unit, read)}`).join(", "));

	function point(event: PointerEvent & { currentTarget: HTMLElement }) {
		const { left, width } = event.currentTarget.getBoundingClientRect();
		if (width) step = Math.min(last, Math.max(0, Math.round(((event.clientX - left) / width) * last)));
	}
	function press(event: KeyboardEvent) {
		const next = stepForKey(event.key, step, last);
		if (next === null) return;
		event.preventDefault();
		step = next;
	}
</script>

<div role="group" aria-label={METRICS[result.template]} class="flex min-w-0 flex-col gap-1.5 border-t pt-2">
	<div class="flex flex-wrap items-baseline justify-between gap-x-3">
		<h4 class="font-medium">{METRICS[result.template]}</h4>
		<span class={result.coverage === "complete" ? "text-muted-foreground" : "text-amber-600 dark:text-amber-400"}>{COVERAGE[result.coverage]}</span>
	</div>
	{#if result.message}<p class="text-muted-foreground">{result.message}</p>{/if}
	{#if chart}
		<div class="flex justify-between gap-2 tabular-nums text-muted-foreground">
			<span>{formatMetric(chart.max, result.unit)}</span>
			<span>{readTime ?? "Last sample"}</span>
		</div>
		<div
			role="slider"
			tabindex="0"
			aria-label={`${METRICS[result.template]} samples`}
			aria-valuemin={0}
			aria-valuemax={last}
			aria-valuenow={read ?? last}
			aria-valuetext={`${readTime ?? "Last sample"}: ${spoken}`}
			class="relative h-18 cursor-crosshair touch-pan-y rounded-sm bg-surface-1/60 outline-none focus-visible:ring-2 focus-visible:ring-ring/60"
			onpointermove={point}
			onpointerleave={() => (step = null)}
			onfocus={(event) => { if (event.currentTarget.matches(":focus-visible")) step ??= last; }}
			onblur={() => (step = null)}
			onkeydown={press}
		>
			<svg viewBox={`0 0 ${CHART.width} ${CHART.height}`} preserveAspectRatio="none" class="absolute inset-0 size-full" fill="none" aria-hidden="true">
				{#each chart.references as line (line.label)}
					<line x1="0" x2={CHART.width} y1={line.y} y2={line.y} stroke="var(--muted-foreground)" stroke-dasharray="4 4" vector-effect="non-scaling-stroke" />
				{/each}
				{#each chart.lines as line, index (index)}
					<path d={line.path} stroke={colors.get(line.name)} stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" vector-effect="non-scaling-stroke" />
				{/each}
				{#if read !== null}
					<line x1={chart.x(read)} x2={chart.x(read)} y1="0" y2={CHART.height} stroke="var(--foreground)" stroke-opacity="0.6" vector-effect="non-scaling-stroke" />
				{/if}
			</svg>
		</div>
		<div class="flex justify-between gap-2 tabular-nums text-muted-foreground">
			<span>{time(window.start)}</span><span>{time(window.end)}</span>
		</div>
	{/if}
	{#each boundTexts(result, chart) as text (text)}<p class="text-muted-foreground">{text}</p>{/each}
	{#if result.series.length}
		<ul class="flex max-h-32 flex-col gap-0.5 overflow-y-auto">
			{#each result.series as series, index (index)}
				{@const name = seriesName(series)}
				{@const sample = sampleText(series, result.unit, read)}
				<li aria-label={`${name}: ${sample}`} class="flex min-w-0 items-center gap-2">
					<span class="h-0.5 w-3 shrink-0 rounded-full" style:background-color={colors.get(name)} aria-hidden="true"></span>
					<span class="min-w-0 flex-1 truncate" title={name}>{name}</span>
					<span class={["shrink-0 tabular-nums", sample === "No sample" && "text-muted-foreground"]}>{sample}</span>
				</li>
			{/each}
		</ul>
	{/if}
	{#if result.truncated && !result.message}<p class="text-muted-foreground">More series match than are shown.</p>{/if}
</div>
