<script lang="ts">
	import { formatExactTimestamp } from "@/components/timestamp-format";
	import type { AreaConnection } from "@/lib/area-props";
	import type { FluxAdminInventory } from "@/lib/gitops-admin-types";
	import { settingsStore } from "@/lib/settings-store";
	import AdminNotes from "./AdminNotes.svelte";
	import { gapLines } from "./admin-rows";
	import AdminSectionList from "./AdminSectionList.svelte";
	import FluxExport from "./FluxExport.svelte";
	import { fluxSections, kindLines } from "./flux-rows";

	let { inventory, ...connection }: AreaConnection & { inventory: FluxAdminInventory } = $props();

	const sections = $derived(
		fluxSections(inventory, (value) => formatExactTimestamp(value, $settingsStore.timestampTimezone) ?? value).filter(({ rows }) => rows.length > 0),
	);
</script>

{#if inventory.access.allowed}
	{#if inventory.state === "notInstalled"}<p class="text-muted-foreground">Flux is not installed in this context.</p>{/if}
	{#each sections as section (section.name)}<AdminSectionList {section} />{/each}
	<AdminNotes lines={[...kindLines(inventory), ...gapLines(inventory.readGaps)]} />
	<div class="border-t pt-3"><FluxExport {...connection} /></div>
{:else}
	<p class="wrap-anywhere">{inventory.access.reason ?? `Administration needs ${inventory.access.requiredPermission}.`}</p>
{/if}
