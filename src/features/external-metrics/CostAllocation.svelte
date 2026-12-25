<script lang="ts">
	import type { AreaConnection } from "@/lib/area-props";
	import Choice from "./Choice.svelte";
	import CostReport from "./CostReport.svelte";

	let { client, contexts, namespaces, kubeconfigEnvVar, ready }: Omit<AreaConnection, "context"> & {
		/** The primary context first. A provider belongs to one of them. */
		contexts: readonly string[];
		/** The workspace's namespaces. Empty means all namespaces. */
		namespaces: readonly string[];
		ready: boolean;
	} = $props();

	let chosen = $state<string | null>(null);
	const context = $derived(contexts.find((name) => name === chosen) ?? contexts[0]);
</script>

{#if context}
	{#key context}
		<CostReport {client} {context} {kubeconfigEnvVar} {namespaces} active={ready} title="Cost allocation" controls={contexts.length > 1 ? contextChoice : undefined} />
	{/key}
{/if}

{#snippet contextChoice()}
	<div><Choice label="Context" value={context ?? ""} options={contexts.map((name) => ({ value: name, label: name }))} onChange={(name) => (chosen = name)} /></div>
{/snippet}
