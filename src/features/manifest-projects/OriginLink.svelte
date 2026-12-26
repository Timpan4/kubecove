<script lang="ts">
	import { Button } from "@/components/ui/svelte";
	import type { PlanItemOrigin } from "@/lib/plans-types";
	import { originLabel } from "./manifest-model";
	import { manifestProject } from "./project-store.svelte";

	let { origin, onOpen = (target) => manifestProject.show(target) }: { origin: PlanItemOrigin; onOpen?: (origin: PlanItemOrigin) => void } = $props();
</script>

{#if manifestProject.has(origin.path)}
	<Button variant="ghost" type="button" onclick={() => onOpen(origin)}
		class="h-auto justify-start whitespace-normal p-0 cursor-pointer rounded-sm text-left font-mono text-muted-foreground underline decoration-dotted underline-offset-2 wrap-anywhere hover:text-foreground focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring">{originLabel(origin)}</Button>
{:else}
	<span class="font-mono text-muted-foreground wrap-anywhere">{originLabel(origin)}</span>
{/if}
