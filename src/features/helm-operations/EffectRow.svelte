<script lang="ts">
	import { ChevronRight } from "lucide-svelte";
	import { Badge, Button } from "@/components/ui/svelte";
	import { STATUS_BADGE_STYLES } from "@/components/status-badge-styles";
	import { buildCompactUnifiedDiff, diffLineClassName } from "@/features/resource-detail/yamlTabDiff";
	import type { Label } from "./helm-operations-model";

	let { title, outcome, notes = [], diff, manifest }: {
		title: string;
		outcome?: Label;
		notes?: readonly (string | undefined)[];
		/** Both sides, already redacted. */
		diff?: { before: string; after: string };
		manifest?: string;
	} = $props();

	let open = $state(false);
	const badge = $derived(outcome && STATUS_BADGE_STYLES[outcome.tone]);
	const shownNotes = $derived(notes.filter((note) => note !== undefined && note !== ""));
	const what = $derived(diff ? "Changes" : manifest ? "Manifest" : null);
	const lines = $derived(open && diff ? buildCompactUnifiedDiff(diff.before, diff.after) : []);
</script>

<li class="min-w-0 py-2.5">
	<span data-line class="flex flex-wrap items-start justify-between gap-2">
		<span class="min-w-0 flex-1 wrap-anywhere text-sm font-medium">{title}</span>{#if outcome && badge}<span class="sr-only">{": "}</span><Badge variant={badge.variant} class={badge.className}>{outcome.label}</Badge>{/if}
	</span>
	{#each shownNotes as note, index (index)}<p class="mt-1 wrap-anywhere text-muted-foreground">{note}</p>{/each}
	{#if what}
		<Button type="button" variant="ghost" size="sm" class="mt-1 -ml-2" aria-expanded={open} aria-label={`${what} of ${title}`} onclick={() => (open = !open)}>
			<ChevronRight class={open ? "rotate-90" : ""} data-icon="inline-start" aria-hidden="true" />{what}
		</Button>
		{#if open}
			<!-- svelte-ignore a11y_no_noninteractive_tabindex -- Long text scrolls, so the keyboard has to reach it. -->
			<pre tabindex="0" class="mt-1 max-h-[40vh] overflow-auto rounded-md border bg-muted/15 p-3 font-mono text-xs leading-5" aria-label={`${what} text of ${title}`}>{#if diff}{#each lines as line, index (index)}<span class={diffLineClassName(line.type)}>{line.text}{"\n"}</span>{/each}{:else}{manifest}{/if}</pre>
		{/if}
	{/if}
</li>
