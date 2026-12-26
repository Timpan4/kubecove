<script lang="ts">
	import AreaSection from "@/components/AreaSection.svelte";
	import FriendlyError from "@/components/FriendlyError.svelte";
	import { STATUS_BADGE_STYLES } from "@/components/status-badge-styles";
	import { Badge, Button, Select, SelectContent, SelectGroup, SelectItem, SelectTrigger, SelectValue, Spinner } from "@/components/ui/svelte";
	import type { ManifestChange, ManifestComparison, ManifestFieldChange } from "@/lib/manifest-projects-types";
	import type { LatestRead } from "./latest-read.svelte";
	import { CHANGE_LABELS, type CompareChoices, type CompareOption, changeText, objectName, plural } from "./manifest-model";
	import OriginLink from "./OriginLink.svelte";
	import ProjectDiagnostics from "./ProjectDiagnostics.svelte";

	let { choices, read, blocked, onCompare, onReset }: {
		choices: CompareChoices;
		read: LatestRead<ManifestComparison>;
		blocked: string | null;
		onCompare: (left: CompareOption, right: CompareOption) => void;
		onReset: () => void;
	} = $props();

	const TONES = { added: "success", removed: "error", changed: "warning", notCompared: "neutral", unchanged: "neutral" } as const satisfies Record<ManifestChange, string>;
	let picked = $state("");
	const right = $derived(choices.options.find(({ key }) => key === picked));
	const values = $derived(choices.left.source.type === "values");
	const changed = $derived(read.value?.objects.filter(({ change }) => change !== "unchanged") ?? []);
	const unchanged = $derived((read.value?.objects.length ?? 0) - changed.length);
</script>

{#snippet fieldRows(fields: readonly ManifestFieldChange[])}
	<ul class="mt-1 flex flex-col gap-1">
		{#each fields as field (field.path)}
			<li class="wrap-anywhere" aria-label={field.path}><span class="font-mono">{field.path}</span>: <span class="text-muted-foreground">{changeText(field)}</span></li>
		{/each}
	</ul>
{/snippet}

<AreaSection title="Entry comparison">
	<div class="flex flex-wrap items-center gap-2">
		<span class="wrap-anywhere">{choices.left.label}</span><span class="text-muted-foreground" aria-hidden="true">→</span>
		<Select value={right?.key ?? ""} items={choices.options.map(({ key, label }) => ({ value: key, label }))}
			onValueChange={(next: string) => { picked = next; onReset(); }}>
			<SelectTrigger ariaLabel="Compare with" class="w-72 max-w-full"><SelectValue placeholder={values ? "Choose a values file" : "Choose an entry"} /></SelectTrigger>
			<SelectContent><SelectGroup>
				{#each choices.options as { key, label } (key)}<SelectItem value={key} {label}>{label}</SelectItem>{/each}
			</SelectGroup></SelectContent>
		</Select>
		<Button type="button" variant="outline" size="sm" disabled={!right || blocked !== null || read.pending} onclick={() => { if (right) onCompare(choices.left, right); }}>Compare</Button>
		{#if read.pending}<Spinner />{/if}
	</div>
	{#if blocked}<p class="text-muted-foreground">{blocked}</p>{/if}
	{#if read.error}
		<FriendlyError error={read.error} mode="compact" context={{ fallbackTitle: "Could not compare" }} />
	{:else if read.value}
		{#if read.value.partialReason}<p role="status" class="rounded-md border border-amber-500/35 bg-amber-500/5 p-2 wrap-anywhere">{read.value.partialReason}</p>{/if}
		{#if values}
			{#if read.value.values.length}{@render fieldRows(read.value.values)}
			{:else}<p class="text-muted-foreground">{read.value.partialReason ? "No difference could be shown." : "Both files have the same values."}</p>{/if}
		{:else}
			<ul class="flex flex-col divide-y">
				{#each changed as { object, change, left, right: after, fields, reason }, index (index)}
					{@const badge = STATUS_BADGE_STYLES[TONES[change]]}
					<li class="min-w-0 py-1.5" aria-label={`${CHANGE_LABELS[change]}: ${objectName(object)}`}>
						<div class="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1">
							<Badge variant={badge.variant} class={badge.className}>{CHANGE_LABELS[change]}</Badge>
							<span class="min-w-0 flex-1 basis-48 font-medium wrap-anywhere">{objectName(object)}</span>
							{#if left}<OriginLink origin={left.origin} />{/if}
							{#if after && (after.origin.path !== left?.origin.path || after.origin.line !== left?.origin.line)}<OriginLink origin={after.origin} />{/if}
						</div>
						{#if reason}<p class="text-muted-foreground wrap-anywhere">{reason}</p>{/if}
						{#if fields.length}{@render fieldRows(fields)}{/if}
					</li>
				{/each}
			</ul>
			<p class="text-muted-foreground">{changed.length === 0 && !read.value.partialReason ? "Both entries render the same objects." : `${plural(unchanged, "object")} unchanged.`}</p>
		{/if}
		{#if read.value.diagnostics.length}<ProjectDiagnostics diagnostics={read.value.diagnostics} />{/if}
	{/if}
</AreaSection>
