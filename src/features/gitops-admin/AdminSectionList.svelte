<script lang="ts">
	import type { Snippet } from "svelte";
	import { STATUS_BADGE_STYLES } from "@/components/status-badge-styles";
	import { Badge } from "@/components/ui/svelte";
	import { type AdminRow, type AdminSection, rowLabel } from "./admin-rows";

	let {
		section,
		actions,
		editor,
		rowActions,
	}: {
		section: AdminSection;
		actions?: Snippet;
		editor?: Snippet;
		rowActions?: Snippet<[AdminRow]>;
	} = $props();
</script>

<div role="group" aria-label={section.name} class="flex min-w-0 flex-col gap-1.5">
	<div class="flex min-h-6 flex-wrap items-center gap-2">
		<h4 class="font-medium">{section.name}</h4>
		<span class="tabular-nums text-muted-foreground" aria-hidden="true">{section.rows.length}</span>
		{#if actions}<div class="ml-auto flex flex-wrap gap-1">{@render actions()}</div>{/if}
	</div>
	{@render editor?.()}
	{#if section.rows.length}
		<ul class="divide-y rounded-md border">
			{#each section.rows as row (row.key)}
				{@const quiet = row.parts.filter(({ tone, alert }) => !tone && !alert)}
				<li aria-label={rowLabel(row)} class="flex min-w-0 flex-wrap items-start justify-between gap-x-3 gap-y-1 px-2.5 py-1.5">
					<div class="min-w-0 flex-1 basis-56">
						<div class="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1">
							<span class="min-w-0 wrap-anywhere font-medium">{row.name}</span>
							{#each row.parts as { text, tone }, index (index)}
								{#if tone}<Badge variant={STATUS_BADGE_STYLES[tone].variant} class={STATUS_BADGE_STYLES[tone].className}>{text}</Badge>{/if}
							{/each}
						</div>
						{#each row.parts as { text, alert }, index (index)}
							{#if alert}<p class="wrap-anywhere text-destructive">{text}</p>{/if}
						{/each}
						{#if quiet.length}<p class="wrap-anywhere text-muted-foreground">{quiet.map(({ text }) => text).join(" · ")}</p>{/if}
						{#each row.notes as note, index (index)}<p data-row-note class="wrap-anywhere text-muted-foreground">{note}</p>{/each}
					</div>
					{#if rowActions}<div class="flex shrink-0 flex-wrap gap-1">{@render rowActions(row)}</div>{/if}
				</li>
			{/each}
		</ul>
	{/if}
</div>
