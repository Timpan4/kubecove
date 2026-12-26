<script lang="ts">
	import type { AreaConnection } from "@/lib/area-props";
	import type { ArgoAdminInventory, GitOpsAdminChange } from "@/lib/gitops-admin-types";
	import AdminNotes from "./AdminNotes.svelte";
	import { gapLines } from "./admin-rows";
	import ArgoInstance from "./ArgoInstance.svelte";

	let {
		inventory,
		runs,
		onReview,
		...connection
	}: AreaConnection & {
		inventory: ArgoAdminInventory;
		/** Goes up when a change starts, which closes the form it came from. */
		runs: number;
		/** Without it the administration is read-only. */
		onReview?: (namespace: string, change: GitOpsAdminChange) => void;
	} = $props();

	/** A user without access sees only the reason. */
	const readable = $derived(inventory.instances.length === 0 || inventory.instances.some(({ access }) => access.allowed));
</script>

{#each inventory.instances as instance (`${instance.namespace}/${instance.instance ?? ""}`)}
	{#if instance.access.allowed}
		<ArgoInstance {...connection} {instance} {runs} onReview={onReview && ((change) => onReview(instance.namespace, change))} />
	{:else}
		<p class="wrap-anywhere">{instance.access.reason ?? `Administration needs ${instance.access.requiredPermission}.`}</p>
	{/if}
{:else}
	<p class="text-muted-foreground">{inventory.state === "notInstalled" ? "Argo CD is not installed in this context." : "No Argo CD instance was found in what could be read."}</p>
{/each}
{#if readable}<AdminNotes lines={gapLines(inventory.readGaps)} />{/if}
