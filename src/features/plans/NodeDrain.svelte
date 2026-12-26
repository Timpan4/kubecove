<script lang="ts">
	import { untrack } from "svelte";
	import { Button, Checkbox, Input } from "@/components/ui/svelte";
	import type { PlanRun } from "@/lib/plans-types";
	import type { TauriClient } from "@/lib/tauri";
	import { previewPlan } from "@/lib/tauri-plans";
	import type { ResourceSummary } from "@/lib/types";
	import PlanDialog from "./PlanDialog.svelte";
	import PlanRunNotice from "./PlanRunNotice.svelte";
	import { DRAIN_DEFAULTS, drainOptions, isActiveRun } from "./plan-model";
	import { createPlanSession, type PlanView } from "./plan-session";

	let {
		client,
		resource,
		uid,
		kubeconfigSourceKey,
		sourceReady,
	}: {
		client: TauriClient;
		resource: ResourceSummary;
		/** The UID of the opened Node. Undefined until it was read. */
		uid: string | undefined;
		kubeconfigSourceKey?: string;
		sourceReady: boolean;
	} = $props();

	const choices = [
		["ignoreDaemonSets", "Leave DaemonSet Pods in place", "Without this, a DaemonSet Pod on the Node blocks the drain."],
		["deleteEmptyDirData", "Evict Pods with emptyDir data", "The data in their emptyDir volumes is lost."],
		["evictUnmanaged", "Evict Pods without a controller", "Nothing creates these Pods again."],
	] as const;

	const isNode = $derived(resource.kind === "Node" && !resource.dynamic);
	const scopeKey = $derived(JSON.stringify([resource.cluster, resource.name, uid, kubeconfigSourceKey, sourceReady]));
	let form = $state({ ...DRAIN_DEFAULTS });
	let error = $state<string | null>(null);
	let runsError = $state<string | null>(null);
	let view = $state.raw<PlanView | null>(null);
	const session = untrack(() => createPlanSession({ client }));
	$effect(() => session.subscribe((next) => (view = next)));
	$effect(() => () => session.reset());

	/** A drain of this Node, not of an earlier one with its name. */
	function isThisDrain({ kind, clusterContext, items }: PlanRun) {
		return kind === "nodeDrain" && clusterContext === resource.cluster
			&& items.some(({ target, uid: written }) => target.kind === "Node" && target.name === resource.name && (!written || written === uid));
	}
	$effect(() => {
		if (!scopeKey) return;
		untrack(() => {
			session.reset();
			form = { ...DRAIN_DEFAULTS };
			error = null;
			runsError = null;
			if (!isNode || !uid || !sourceReady) return;
			const started = scopeKey;
			void session.reconnect(isThisDrain).then((failure) => {
				if (scopeKey === started) runsError = failure;
			});
		});
	});

	const busy = $derived(view !== null && (view.phase === "starting" || (view.run !== null && view.phase === "running" && isActiveRun(view.run))));

	function review() {
		const { options, error: invalid } = drainOptions(form);
		error = invalid;
		if (!options || !uid) return;
		const request = { clusterContext: resource.cluster, intent: { source: "nodeDrain", node: resource.name, uid, options }, kubeconfigEnvVar: kubeconfigSourceKey } as const;
		void session.review((onFailure) => previewPlan(client, { ...request, onFailure }));
	}
</script>

{#if isNode}
	<section aria-label="Node drain" class="mb-4 flex min-w-0 flex-col gap-3 border-b pb-4 text-sm">
		<h3 class="text-xs font-semibold uppercase text-muted-foreground">Drain</h3>
		<p class="text-xs text-muted-foreground">Cordons this Node, then evicts its Pods one by one. PodDisruptionBudgets are respected. The Node stays cordoned afterwards.</p>
		{#if !sourceReady}
			<p class="text-xs text-muted-foreground">The selected Kubernetes context is unavailable.</p>
		{:else if !uid}
			<p class="text-xs text-muted-foreground">Drain is available once this Node's details are loaded.</p>
		{:else}
			<PlanRunNotice {session} />
			{#if runsError}<p role="status" class="wrap-anywhere text-xs">Earlier drains of this Node could not be read, so one may still run. {runsError}</p>{/if}
			<fieldset class="flex min-w-0 flex-col gap-3" disabled={busy}>
				{#each choices as [name, label, effect] (name)}
					<label class="flex items-start gap-2 text-xs">
						<Checkbox class="mt-0.5" aria-label={label} checked={form[name]} disabled={busy} onCheckedChange={(checked) => (form[name] = checked)} />
						<span class="min-w-0"><span class="font-medium">{label}</span><span class="block text-muted-foreground">{effect}</span></span>
					</label>
				{/each}
				<div class="flex flex-wrap gap-3">
					<label class="grid w-56 gap-1 text-xs text-muted-foreground">Grace period in seconds<Input inputmode="numeric" placeholder="Each Pod's own" bind:value={form.gracePeriod} /></label>
					<label class="grid w-56 gap-1 text-xs text-muted-foreground">Wait per Pod in seconds<Input inputmode="numeric" placeholder="Default" bind:value={form.podTimeout} /></label>
				</div>
				{#if error}<p role="alert" class="text-xs text-destructive">{error}</p>{/if}
				<div><Button type="button" variant="outline" size="sm" onclick={review}>Review drain</Button></div>
			</fieldset>
		{/if}
	</section>
	<PlanDialog {session} subject="Node drain" />
{/if}
