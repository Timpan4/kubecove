<script lang="ts">
	import { onMount } from "svelte";
	import { createFiniteReadRequest } from "@/lib/finite-read-lifecycle";
	import { cancelBackendRequests, getRequestPath, type TauriClient } from "@/lib/tauri";
	import type { ResourceSummary } from "@/lib/types";
	import { comparePaths, pathOutcome, pathSideFailure, pathSideRead, type PathSideRead } from "./path-compare";

	// One comparison of two copies. The parent mounts a new one for each Compare and destroys it when
	// the choice changes, which cancels both reads and drops any late reply.
	let { client, left, right, kubeconfigSourceKey }: {
		client: TauriClient;
		left: ResourceSummary;
		right: ResourceSummary;
		kubeconfigSourceKey?: string;
	} = $props();

	let leftRead = $state.raw<PathSideRead>({ kind: "loading" });
	let rightRead = $state.raw<PathSideRead>({ kind: "loading" });
	const comparison = $derived(comparePaths(leftRead, rightRead));

	onMount(() => {
		let active = true;
		const scope = createFiniteReadRequest("compare-path", "compare-path").requestId;
		const read = (row: ResourceSummary, settle: (result: PathSideRead) => void) =>
			getRequestPath(client, row, kubeconfigSourceKey, createFiniteReadRequest(scope, "compare-path"))
				.then((path) => pathSideRead(row, path), pathSideFailure)
				.then((result) => { if (active) settle(result); });
		void read(left, (result) => (leftRead = result));
		void read(right, (result) => (rightRead = result));
		return () => {
			active = false;
			void cancelBackendRequests(client, scope).catch(() => {});
		};
	});
</script>

{#snippet sideCard(role: string, row: ResourceSummary, read: PathSideRead)}
	<div role="group" aria-label={`${role} path · ${row.cluster}`} class="flex min-w-0 flex-col gap-1 rounded-md border p-2">
		<p class="wrap-anywhere font-medium text-foreground">{role} · {row.cluster}</p>
		<p class="wrap-anywhere text-muted-foreground">{row.kind} {row.namespace}/{row.name}</p>
		{#if read.kind === "loading"}<p class="text-muted-foreground">Reading the configured path…</p>
		{:else if read.kind === "failed"}<p class="break-words text-destructive">{read.message}</p>
		{:else}{#each pathOutcome(read.path) as line, index (index)}<p class="wrap-anywhere">{line}</p>{/each}{/if}
	</div>
{/snippet}

<section aria-label="Path comparison" class="@container flex min-w-0 flex-col gap-3 text-xs">
	{#if comparison}<p role="status" class="break-words text-sm font-medium">{comparison.headline}</p>{/if}
	<div class="grid gap-2 @min-[38rem]:grid-cols-2">
		{@render sideCard("This copy", left, leftRead)}
		{@render sideCard("Selected copy", right, rightRead)}
	</div>
	{#each comparison?.differences ?? [] as difference (difference.label)}
		<div role="group" aria-label={difference.label} class="grid gap-x-2 gap-y-1 border-b pb-2 @min-[38rem]:grid-cols-2">
			<p class="wrap-anywhere text-muted-foreground @min-[38rem]:col-span-2">{difference.label}</p>
			<p class="wrap-anywhere">This copy: {difference.left}</p>
			<p class="wrap-anywhere">Selected copy: {difference.right}</p>
		</div>
	{/each}
	<p class="text-muted-foreground">Configured routing and observed endpoint state. KubeCove does not send or observe requests.</p>
</section>
