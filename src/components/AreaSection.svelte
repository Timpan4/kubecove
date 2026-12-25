<script lang="ts">
	import type { Snippet } from "svelte";

	let { title, children }: { title: string; children: Snippet } = $props();
</script>

<section aria-label={title} class="@container flex min-w-0 flex-col gap-3 rounded-md border bg-background/70 p-3 text-xs">
	<h3 class="font-semibold uppercase text-muted-foreground">{title}</h3>
	{@render children()}
</section>
