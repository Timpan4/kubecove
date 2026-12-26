<script module lang="ts">
	const loadDialog = () => import("./DefinitionDialog.svelte");
</script>

<script lang="ts">
	import { FilePlus2 } from "lucide-svelte";
	import DeferredSurface from "@/components/DeferredSurface.svelte";
	import { Button } from "@/components/ui/svelte";
	import type { AreaConnection, OpenResource } from "@/lib/area-props";
	import type { DeliveryProvider } from "@/lib/delivery-types";

	let { client, context, kubeconfigEnvVar, workspaceId, provider, ready, onOpenResource }: AreaConnection & {
		workspaceId: string;
		provider: DeliveryProvider;
		ready: boolean;
		onOpenResource: OpenResource;
	} = $props();

	let open = $state(false);
	const scope = $derived({ context, kubeconfigEnvVar, workspaceId });
	// A draft belongs to one connection.
	$effect(() => {
		void [context, kubeconfigEnvVar, workspaceId];
		return () => { open = false; };
	});
</script>

<Button type="button" variant="outline" size="sm" disabled={!ready} onclick={() => (open = true)}>
	<FilePlus2 data-icon="inline-start" />New definition
</Button>
{#if open}
	<DeferredSurface load={loadDialog} label="definition draft" showPending={false}>
		{#snippet children(DefinitionDialog)}<DefinitionDialog {client} {scope} start={null} {provider} onClose={() => (open = false)} {onOpenResource} />{/snippet}
	</DeferredSurface>
{/if}
