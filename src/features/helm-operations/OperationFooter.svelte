<script lang="ts">
	import type { Snippet } from "svelte";

	let { dialog, children }: {
		/** The dialog scrolls, so its buttons stay in view at its edge. */
		dialog: boolean;
		children: Snippet;
	} = $props();
</script>

<div class={["flex flex-col gap-3 border-t py-4", dialog ? "sticky -bottom-6 z-10 -mx-6 -mb-6 bg-surface-2 px-6" : ""]}>
	{@render children()}
</div>
