<script lang="ts">
	import { Badge, Button } from "@/components/ui/svelte";
	import { STATUS_BADGE_STYLES } from "@/components/status-badge-styles";
	import { lostRunItems, planSubject, runSummary } from "./plan-model";
	import type { PlanSession, PlanView } from "./plan-session";

	let { session }: { session: PlanSession } = $props();

	let view = $state.raw<PlanView | null>(null);
	$effect(() => session.subscribe((next) => (view = next)));

	const run = $derived(view && !view.open ? view.run : null);
	const summary = $derived.by(() => {
		if (!run) return null;
		const lost = view?.phase === "lost";
		return runSummary(run, lost ? lostRunItems(run.items) : run.items, lost);
	});
	const name = $derived(run ? planSubject(run) : "");
</script>

{#if run && summary}
	{@const badge = STATUS_BADGE_STYLES[summary.tone]}
	<div role="status" aria-label="Plan run" class="flex min-w-0 flex-wrap items-center gap-2 rounded-md border bg-background/70 px-3 py-2 text-xs">
		<span class="font-medium">{name.charAt(0).toUpperCase()}{name.slice(1)}</span>
		<Badge variant={badge.variant} class={badge.className}>{summary.title}</Badge>
		<span class="min-w-0 flex-1 text-muted-foreground">{summary.counts}</span>
		<Button type="button" variant="outline" size="sm" onclick={session.open}>Show run</Button>
	</div>
{/if}
