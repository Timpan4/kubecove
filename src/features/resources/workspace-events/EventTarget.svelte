<script lang="ts">
	import { useQueryClient } from "@tanstack/svelte-query";
	import { onDestroy } from "svelte";
	import { Button } from "@/components/ui/svelte";
	import { buildResourceDetailReadSpec } from "@/features/resource-detail/resourceDetailReadSpec";
	import { createFiniteReadRequest } from "@/lib/finite-read-lifecycle";
	import { getSettingsSnapshot } from "@/lib/settings-store";
	import { cancelBackendRequests, getResourceDetails, isAppError, type TauriClient } from "@/lib/tauri";
	import type { ResourceSummary } from "@/lib/types";
	import type { WorkspaceEvent } from "@/lib/workspace-events";
	import type { WorkspaceReadContext } from "@/lib/workspaceReadContext";
	import { canInspectTarget, matchesTarget } from "./target";

	let { item, client, scope, onInspect, active = $bindable() }: {
		item: WorkspaceEvent;
		active: string;
		client: TauriClient;
		scope: WorkspaceReadContext;
		onInspect: (row: ResourceSummary) => void;
	} = $props();

	const cache = useQueryClient();
	const missing = "The original object is unavailable or has been replaced.";
	let error = $state("");
	let pending = $state("");
	onDestroy(() => {
		if (pending && pending === active) active = "";
		if (pending) void cancelBackendRequests(client, pending).catch(() => {});
		pending = "";
	});

	async function inspect() {
		const { clusterContext, kubeconfigSourceKey, workspaceId } = scope;
		const target = item;
		if (active || !scope.sourceReady || scope.sourceError || !target.kind || !target.name || !canInspectTarget(target, clusterContext)) return;
		const request = createFiniteReadRequest("events", "event-target");
		active = pending = request.requestId;
		error = "";
		try {
			const details = await getResourceDetails(client, clusterContext, target.kind, target.name,
				target.namespace ?? undefined, kubeconfigSourceKey, { ...request, cancelScope: request.requestId });
			if (!pending || item !== target || !scope.sourceReady || scope.sourceError ||
				scope.clusterContext !== clusterContext || scope.kubeconfigSourceKey !== kubeconfigSourceKey || scope.workspaceId !== workspaceId) return;
			if (!matchesTarget(target, details.summary, clusterContext)) {
				error = missing;
				return;
			}
			const settings = getSettingsSnapshot();
			const spec = buildResourceDetailReadSpec(details.summary, kubeconfigSourceKey, settings.yamlViewModeDefault, settings.yamlEncodingDefault);
			cache.setQueryData(spec.detailsQueryKey, details);
			onInspect(details.summary);
		} catch (cause) {
			if (!pending || item !== target) return;
			const kind = isAppError(cause) ? cause.kind : undefined;
			error = kind === "notFound" ? missing : kind === "forbidden" ? "Permission denied for the involved object." : "Could not read the involved object.";
		} finally {
			if (pending === active) active = "";
			pending = "";
		}
	}
</script>

{#if canInspectTarget(item, scope.clusterContext)}
	<Button variant="outline" size="sm" class="self-start" disabled={Boolean(active)}
		aria-label={`Inspect ${item.kind}/${item.name} for ${item.event.reason}`} onclick={inspect}>
		{pending ? "Checking identity…" : "Inspect object"}
	</Button>
	{#if error}<p role="status" class="text-xs text-destructive">{error}</p>{/if}
{:else}
	<p class="text-xs text-muted-foreground">Target identity incomplete or unsupported.</p>
{/if}
