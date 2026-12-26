<script module lang="ts">
	const loadDialog = () => import("./DefinitionDialog.svelte");
</script>

<script lang="ts">
	import { FilePenLine } from "lucide-svelte";
	import DeferredSurface from "@/components/DeferredSurface.svelte";
	import { Button } from "@/components/ui/svelte";
	import type { OpenResource } from "@/lib/area-props";
	import type { TauriClient } from "@/lib/tauri";
	import type { ResourceSummary } from "@/lib/types";
	import type { WorkspaceReadContext } from "@/lib/workspaceReadContext";
	import { definitionTarget } from "./definition-model";

	let { client, resource, uid, workspace, replaced, onOpenResource }: {
		client: TauriClient;
		resource: ResourceSummary;
		/** The UID of the opened object. Undefined until it was read. */
		uid: string | undefined;
		workspace: WorkspaceReadContext;
		/** Another object has this name now, so there is nothing to edit. */
		replaced: boolean;
		onOpenResource: OpenResource;
	} = $props();

	const target = $derived(definitionTarget(resource, uid));
	const scope = $derived({ context: resource.cluster, kubeconfigEnvVar: workspace.kubeconfigSourceKey, workspaceId: workspace.workspaceId });
	const identity = $derived(JSON.stringify([target, scope]));
	/** The object that the dialog was opened for. Another one closes it. */
	let opened = $state<string | null>(null);
</script>

{#if !replaced}
	<Button type="button" variant="outline" size="sm" class="self-start" disabled={!target || !workspace.sourceReady} onclick={() => (opened = identity)}>
		<FilePenLine data-icon="inline-start" />Edit definition
	</Button>
	{#if target && opened === identity}
		<DeferredSurface load={loadDialog} label="definition draft" showPending={false}>
			{#snippet children(DefinitionDialog)}<DefinitionDialog {client} {scope} start={{ target }} onClose={() => (opened = null)} {onOpenResource} />{/snippet}
		</DeferredSurface>
	{/if}
{/if}
