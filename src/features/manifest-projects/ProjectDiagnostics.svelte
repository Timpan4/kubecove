<script lang="ts">
	import AreaSection from "@/components/AreaSection.svelte";
	import { STATUS_BADGE_STYLES } from "@/components/status-badge-styles";
	import { Badge, Button } from "@/components/ui/svelte";
	import type { ManifestDiagnostic } from "@/lib/manifest-projects-types";
	import { SEVERITY_TONES } from "./manifest-model";
	import OriginLink from "./OriginLink.svelte";

	let { diagnostics }: { diagnostics: readonly ManifestDiagnostic[] } = $props();

	const PAGE = 100;
	let shown = $state(PAGE);
</script>

<AreaSection title="Project diagnostics">
	{#if diagnostics.length === 0}
		<p class="text-muted-foreground">No problems found in the files.</p>
	{:else}
		<ul class="flex flex-col divide-y">
			{#each diagnostics.slice(0, shown) as { severity, code, message, origin, fieldPath }, index (index)}
				{@const badge = STATUS_BADGE_STYLES[SEVERITY_TONES[severity]]}
				<li class="flex min-w-0 flex-wrap items-baseline gap-x-2 gap-y-1 py-1.5" aria-label={`${severity}: ${message}`} data-code={code}>
					<Badge variant={badge.variant} class={badge.className}>{severity}</Badge>
					<span class="min-w-0 flex-1 basis-60 wrap-anywhere">{message}{#if fieldPath}{" "}<span class="font-mono text-muted-foreground">{fieldPath}</span>{/if}</span>
					{#if origin}<OriginLink {origin} />{/if}
				</li>
			{/each}
		</ul>
		{#if diagnostics.length > shown}
			<Button type="button" variant="outline" size="sm" class="self-start" onclick={() => (shown += PAGE)}>Show more ({diagnostics.length - shown})</Button>
		{/if}
	{/if}
</AreaSection>
