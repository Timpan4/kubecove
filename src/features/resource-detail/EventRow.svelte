<script lang="ts">
	import type { ResourceEventSummary } from "@/lib/types";
	let { event, source, age, time, exact }: {
		event: ResourceEventSummary;
		source: string;
		age: string;
		time: string;
		exact: string;
	} = $props();
	const warning = $derived(event.eventType.toLowerCase() === "warning");
</script>

<article data-event-row class:warning class="grid min-w-0 items-start gap-2 border-b py-3 last:border-b-0">
	<time class="text-xs tabular-nums text-muted-foreground" datetime={event.lastSeenAt} title={exact}>{time}</time>
	<span aria-hidden="true"></span>
	<div class="grid min-w-0 gap-1 wrap-anywhere">
		<strong class="text-xs">{event.reason || event.eventType}</strong>
		<p>{event.message}</p>
		<small class="text-xs text-muted-foreground">
			{source} · {age} · {event.namespace ?? "cluster"}
			{#if event.reason} · {event.eventType}{/if}
			{#if event.count > 1} · {event.count} occurrences{/if}
		</small>
	</div>
</article>

<style>
	article { grid-template-columns: 96px var(--kc-dot) minmax(0, 1fr); }
	article > span { width: var(--kc-dot); height: var(--kc-dot); margin-top: 5px; border-radius: 50%; background: var(--kc-success); }
	.warning > span { background: var(--kc-warning); }
	.warning strong { color: var(--kc-warning); }
	p { font-size: var(--kc-body); line-height: var(--kc-body-line); }
</style>
