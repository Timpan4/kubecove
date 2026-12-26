<script lang="ts">
	import type { PlanItemOrigin } from "@/lib/plans-types";
	import { originLabel } from "./manifest-model";
	import { manifestProject } from "./project-store.svelte";

	let { origin, onOpen = (target) => manifestProject.show(target) }: { origin: PlanItemOrigin; onOpen?: (origin: PlanItemOrigin) => void } = $props();
</script>

{#if manifestProject.has(origin.path)}
	<button type="button" onclick={() => onOpen(origin)}
		class="cursor-pointer rounded-sm text-left font-mono text-muted-foreground underline decoration-dotted underline-offset-2 wrap-anywhere hover:text-foreground focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring">{originLabel(origin)}</button>
{:else}
	<span class="font-mono text-muted-foreground wrap-anywhere">{originLabel(origin)}</span>
{/if}
