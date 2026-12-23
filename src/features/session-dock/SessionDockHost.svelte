<script module lang="ts">
	// xterm loads with the first session, not with the workspace.
	const loadDock = () => import("./SessionDock.svelte");
</script>

<script lang="ts">
	import { onDestroy } from "svelte";
	import DeferredSurface from "@/components/DeferredSurface.svelte";
	import type { TauriClient } from "@/lib/tauri";
	import type { WorkspaceReadContext } from "@/lib/workspaceReadContext";
	import { sessionDock } from "./dock.svelte";

	let { client, workspaceReadContext }: {
		client: TauriClient;
		workspaceReadContext: WorkspaceReadContext;
	} = $props();

	// Sessions belong to the kubeconfig source that opened them.
	$effect(() => {
		if (workspaceReadContext.sourceReady) sessionDock.keepSource(workspaceReadContext.kubeconfigSourceKey);
	});

	// The host mounts once per workspace scope. Leaving it ends every session.
	onDestroy(() => sessionDock.clear());
</script>

{#if !sessionDock.empty}
	<DeferredSurface load={loadDock} label="sessions">
		{#snippet children(SessionDock)}
			<SessionDock {client} />
		{/snippet}
	</DeferredSurface>
{/if}
