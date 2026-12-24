<script lang="ts">
	import { Button } from "@/components/ui/svelte";
	import type { ArgoApplicationInspector } from "@/lib/types";
	import { argoOperationProgress, argoValue } from "./argo-operation-progress";

	let { inspector, transport, canOperate, retryBlocked, terminateBlocked, onRetry, onTerminate }: {
		inspector: ArgoApplicationInspector;
		transport: "connected" | "kubernetes";
		canOperate: boolean;
		retryBlocked: boolean;
		/** A request is being reviewed or submitted. The running operation itself does not block this. */
		terminateBlocked: boolean;
		onRetry: () => void;
		onTerminate: () => void;
	} = $props();
	const progress = $derived(argoOperationProgress(inspector));
	const running = $derived(progress.phase === "Running");
	const recorded = $derived(!progress.active && Boolean(argoValue(inspector.operationState, "operation", "sync")));
</script>

{#if running || recorded}
	<div class="flex flex-wrap items-center gap-2 text-xs">
		{#if running}
			<Button type="button" size="sm" variant="outline" disabled={!canOperate || terminateBlocked || transport !== "connected"} onclick={onTerminate}>Terminate operation</Button>
			{#if transport !== "connected"}<span class="text-muted-foreground">Terminating an operation needs a connected Argo CD profile.</span>{/if}
		{:else}
			<Button type="button" size="sm" variant="outline" disabled={!canOperate || retryBlocked} onclick={onRetry}>Retry recorded sync</Button>
		{/if}
	</div>
{/if}
