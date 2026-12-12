<script lang="ts">
	import { portForwardLocalUrl } from "./helpers";
	import type { LiveSessionReadItem } from "./liveSessionReadModel";

	let { items, showKubeconfigSourceLabels, partial = false }: {
		items: LiveSessionReadItem[];
		partial?: boolean;
		showKubeconfigSourceLabels: boolean;
	} = $props();
</script>

{#if items.length}
	<section class="space-y-2 rounded-md border p-3 text-xs">
		<h3 class="font-semibold">Other contexts ({items.length}{partial ? ", partial" : ""})</h3>
		<p class="text-muted-foreground">Switch to the listed context to manage these sessions.</p>
		{#each items as item (item.kind + item.session.id)}
			{@const session = item.session}
			<div class="break-all border-t pt-2">
				<div class="font-medium">{session.clusterContext} · {session.namespace}/{#if item.kind === "portForward"}{item.session.targetKind}/{item.session.targetName}:{item.session.remotePort}{:else}Pod/{item.session.podName} · Exec{/if}</div>
				<div class="text-muted-foreground">
					{#if item.kind === "portForward"}{portForwardLocalUrl(item.session)} · {/if}{session.status}
					{#if showKubeconfigSourceLabels && session.kubeconfigSourceLabel} · {session.kubeconfigSourceLabel}{/if}
				</div>
			</div>
		{/each}
	</section>
{/if}
