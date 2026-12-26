<script lang="ts">
	import { Button } from "@/components/ui/svelte";
	import type { HealthFilter, HealthSummary } from "./helpers";

	let { summary, selected, onSelect }: {
		summary: HealthSummary;
		selected: HealthFilter;
		onSelect: (filter: HealthFilter) => void;
	} = $props();

	const items = [
		["all", "Total", "total"],
		["healthy", "Healthy", "healthy"],
		["attention", "Needs attention", "attention"],
		["degraded", "Degraded", "degraded"],
		["unknown", "Unknown", "unknown"],
		["notEvaluated", "Not evaluated", "notEvaluated"],
		["restarted", "Restart evidence", "restartEvidence"],
	] as const;
</script>

<div class="mt-2 flex flex-wrap gap-1 border-t pt-1.5" role="group" aria-label="Resource health summary">
	{#each items as [filter, label, key] (filter)}
		<Button
			type="button"
			variant="ghost"
			size="sm"
			class={`h-7 gap-1.5 px-2 text-xs font-normal ${selected === filter ? "bg-accent shadow-[inset_0_-2px_var(--ring)]" : "text-muted-foreground"}`}
			aria-pressed={selected === filter}
			onclick={() => onSelect(filter)}
		>
			{label}
			<strong data-filter={summary[key] ? filter : undefined} class="tabular-nums">{summary[key]}</strong>
		</Button>
	{/each}
</div>

<style>
	[data-filter="healthy"] { color: var(--kc-success); }
	[data-filter="attention"] { color: var(--kc-warning); }
	[data-filter="degraded"] { color: var(--kc-danger); }
	strong:not([data-filter]) { color: var(--color-muted-foreground); }
</style>
