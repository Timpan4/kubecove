<script module lang="ts">
	const loadOwner = () => import("./ManifestOwner.svelte");
</script>

<script lang="ts">
	import DeferredSurface from "@/components/DeferredSurface.svelte";
	import { Button } from "@/components/ui/svelte";
	import type { PlanObjectRef } from "@/lib/plans-types";
	import type { TauriClient } from "@/lib/tauri";
	import type { ResourceSummary } from "@/lib/types";

	let { client, resource, uid, kubeconfigEnvVar, onOpenObject, onOpenRelease, onChangeLive }: {
		client: TauriClient;
		resource: ResourceSummary;
		uid: string | undefined;
		kubeconfigEnvVar?: string;
		onOpenObject: (object: PlanObjectRef) => void;
		onOpenRelease?: (name: string, namespace: string) => void;
		/** Shows where this object can be edited under review. */
		onChangeLive: () => void;
	} = $props();

	let open = $state(false);
	const object = $derived(resource.apiVersion && uid
		? { apiVersion: resource.apiVersion, kind: resource.kind, name: resource.name, uid, ...(resource.namespace && { namespace: resource.namespace }) }
		: null);
</script>

{#if !open}
	<Button size="sm" variant="outline" class="mb-3" disabled={!object} title={object ? undefined : "The object's identity is not known yet."} onclick={() => (open = true)}>Change source</Button>
{:else if object}
	<div class="mb-3">
		<DeferredSurface load={loadOwner} label="the source of this object">
			{#snippet children(ManifestOwner)}
				<ManifestOwner {client} context={resource.cluster} {object} {kubeconfigEnvVar} {onOpenObject} {onOpenRelease} {onChangeLive} onClose={() => (open = false)} />
			{/snippet}
		</DeferredSurface>
	</div>
{/if}
