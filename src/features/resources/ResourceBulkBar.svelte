<script lang="ts">
	import { untrack } from "svelte";
	import { Button } from "@/components/ui/svelte";
	import { createPlanSession, PlanDialog, PlanRunNotice, type PlanView } from "@/features/plans";
	import type { TauriClient } from "@/lib/tauri";
	import { previewPlan } from "@/lib/tauri-plans";
	import type { ResourceSummary } from "@/lib/types";
	import { bulkActions, bulkIntent, type BulkAction, type ResourceSelection, selectionKey } from "./resource-selection";

	let {
		client,
		kubeconfigSourceKey,
		scopeKey,
		contexts,
		selection,
		shown,
		matching,
		onSelectMatching,
		onClear,
	}: {
		client: TauriClient;
		kubeconfigSourceKey?: string;
		/** Another scope drops the review. The backend keeps a run. */
		scopeKey: string;
		contexts: readonly string[];
		selection: ResourceSelection;
		/** Rows on this page that are not in a collapsed group. */
		shown: readonly ResourceSummary[];
		/** Every row that matches the scope and the filters, on all pages, in table order. */
		matching: readonly ResourceSummary[];
		onSelectMatching: () => void;
		onClear: () => void;
	} = $props();

	let view = $state.raw<PlanView | null>(null);
	const session = untrack(() => createPlanSession({ client, onStarted: () => onClear() }));
	$effect(() => session.subscribe((next) => (view = next)));
	$effect(() => () => session.reset());
	$effect(() => {
		if (!scopeKey) return;
		untrack(() => {
			session.reset();
			// Only a run that still goes on. An old result says nothing about this table.
			void session.reconnect((run) => run.kind === "bulkAction" && contexts.includes(run.clusterContext) && (run.state === "running" || run.state === "stopping"));
		});
	});

	const rows = $derived([...selection.values()]);
	const available = $derived(bulkActions(rows));
	const isPicked = (row: ResourceSummary) => selection.has(selectionKey(row) ?? "");
	const hidden = $derived(selection.size - shown.filter(isPicked).length);
	const selectable = $derived(selection.size ? matching.filter(({ uid }) => uid) : []);
	const more = $derived(selectable.some((row) => !isPicked(row)));
	const busy = $derived(view?.phase === "starting" || view?.phase === "running");

	function review(action: BulkAction) {
		const [first] = rows;
		if (!first) return;
		const intent = bulkIntent(action, selection, matching);
		void session.review((onFailure) => previewPlan(client, { clusterContext: first.cluster, intent, onFailure, kubeconfigEnvVar: kubeconfigSourceKey }));
	}
</script>

{#if view?.run && !view.open}
	<div class="border-t p-2"><PlanRunNotice {session} /></div>
{/if}
{#if selection.size}
	<div role="group" aria-label="Bulk actions" class="flex flex-wrap items-center gap-2 border-t bg-muted/30 px-3 py-2 text-xs">
		<span class="font-medium" role="status">{selection.size} selected{hidden ? `, ${hidden} not shown here` : ""}</span>
		{#if more}<Button type="button" variant="ghost" size="sm" onclick={onSelectMatching}>Select all {selectable.length} matching</Button>{/if}
		<Button type="button" variant="ghost" size="sm" onclick={onClear}>Clear</Button>
		<div class="ml-auto flex flex-wrap items-center gap-2">
			{#if available.reason}<span class="text-muted-foreground">{available.reason}</span>{/if}
			{#each available.actions as { action, label } (action)}
				<Button type="button" variant={action === "delete" ? "destructive" : "outline"} size="sm" disabled={busy} onclick={() => review(action)}>{label}</Button>
			{/each}
		</div>
	</div>
{/if}
<PlanDialog {session} />
