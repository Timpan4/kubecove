<script lang="ts">
	import type { Snippet } from "svelte";

	let { about, open = $bindable(false), children }: {
		/** What the evidence is for. It tells several disclosures on one page apart. */
		about: string;
		open?: boolean;
		children: Snippet;
	} = $props();
</script>

<!-- Where a section's words come from. The panel shows them on request, so a page stays short. -->
<details bind:open class="rounded-md border bg-background/40 p-2">
	<summary aria-label={`Evidence for ${about}`} class="cursor-pointer font-medium">Evidence</summary>
	<div class="mt-2 flex flex-col gap-3">{@render children()}</div>
</details>
