<script lang="ts">
	import { ChevronRight } from "lucide-svelte";
	import type { Snippet } from "svelte";
	import { cnfast } from "@/lib/utils";

	// Closed until asked for: an external provider is never contacted by opening a page.
	let { title, open = $bindable(false), children }: { title: string; open?: boolean; children: Snippet } = $props();
</script>

<section aria-label={title} class="@container flex min-w-0 flex-col gap-3 rounded-md border bg-background/70 p-3 text-xs">
	<h3 class="font-semibold uppercase text-muted-foreground">
		<button
			type="button"
			aria-expanded={open}
			onclick={() => (open = !open)}
			class="flex w-full cursor-pointer items-center gap-1.5 rounded-sm text-left uppercase outline-none hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring/40"
		>
			<ChevronRight class={cnfast("size-3.5 shrink-0 transition-transform", open && "rotate-90")} />
			{title}
		</button>
	</h3>
	{#if open}{@render children()}{/if}
</section>
