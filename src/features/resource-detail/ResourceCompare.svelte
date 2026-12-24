<script lang="ts">
	import {
		Button,
		Select,
		SelectContent,
		SelectGroup,
		SelectItem,
		SelectTrigger,
		SelectValue,
	} from "@/components/ui/svelte";
	import {
		checkSideIdentity,
		classifySideError,
		compareCandidates,
		compareOptionLabel,
		type ResourceCompareSide,
		type SideFailure,
	} from "@/lib/resource-compare";
	import { createFiniteReadRequest } from "@/lib/finite-read-lifecycle";
	import { cancelBackendRequests, getResourceCompareSide, type TauriClient } from "@/lib/tauri";
	import { resourceKey } from "@/lib/resource-identity";
	import type { ResourceSummary } from "@/lib/types";
	import DeliveryCompare from "./DeliveryCompare.svelte";
	import PathCompare from "./PathCompare.svelte";
	import { canFollowRequest } from "./request-path-model";
	import { buildCompactUnifiedDiff, diffLineClassName, type UnifiedDiffLine } from "./yamlTabDiff";

	interface Props {
		resource: ResourceSummary;
		candidates: ResourceSummary[];
		client: TauriClient;
		kubeconfigSourceKey?: string;
		onInspect: (resource: ResourceSummary) => void;
	}

	type SideState =
		| { ok: true; row: ResourceSummary; side: ResourceCompareSide; text: string }
		| { ok: false; row: ResourceSummary; failure: SideFailure };

	type Phase =
		| { kind: "idle" }
		| { kind: "loading" }
		| { kind: "done"; left: SideState; right: SideState; lines: UnifiedDiffLine[] | null };

	let { resource, candidates, client, kubeconfigSourceKey, onInspect }: Props = $props();

	let selectedKey = $state<string | null>(null);
	let phase = $state.raw<Phase>({ kind: "idle" });
	/** The two copies of the current comparison. Clearing or replacing it cancels their delivery reads. */
	let compared = $state.raw<{ left: ResourceSummary; right: ResourceSummary } | null>(null);
	let controller: AbortController | null = null;

	let open = $state(false);
	let filter = $state("");
	const rows = $derived(compareCandidates(resource, candidates));
	const matches = $derived(filter ? rows.filter(row => compareOptionLabel(row).toLowerCase().includes(filter.toLowerCase())) : rows);
	const visible = $derived(matches.slice(0, 50));
	const selectedRow = $derived(selectedKey ? rows.find((row) => resourceKey(row) === selectedKey) ?? null : null);
	const selectItems = $derived(visible.map((row) => ({ value: resourceKey(row), label: compareOptionLabel(row) })));

	const failureText = {
		denied: "Permission denied. This copy cannot be read.",
		missing: "Not found. This copy no longer exists.",
		stale: "Stale. The object was replaced after the list loaded. Refresh the list.",
		failed: "Could not read this copy.",
	} satisfies Record<SideFailure, string>;

	function cancel() {
		controller?.abort();
		controller = null;
	}

	function reset() {
		cancel();
		phase = { kind: "idle" };
		compared = null;
	}

	function judge(row: ResourceSummary, result: PromiseSettledResult<ResourceCompareSide>): SideState {
		if (result.status === "rejected") {
			const failure = classifySideError(result);
			return { ok: false, row, failure: failure === "cancelled" ? "failed" : failure };
		}
		const identity = checkSideIdentity(row, result.value);
		if (!identity.ok) return { ok: false, row, failure: identity.reason };
		return { ok: true, row, side: result.value, text: result.value.document };
	}

	async function compare() {
		const row = selectedRow;
		if (!row) return;
		cancel();
		const current = new AbortController();
		controller = current;
		phase = { kind: "loading" };
		const focus = resource.uid || !listedUid ? resource : { ...resource, uid: listedUid };
		compared = { left: focus, right: row };
		const scope = createFiniteReadRequest("compare", "compare").requestId;
		current.signal.addEventListener("abort", () => {
			void cancelBackendRequests(client, scope).catch(() => {});
		}, { once: true });
		const read = (target: ResourceSummary) => getResourceCompareSide(
			client, target.cluster, target.kind, target.name, target.namespace ?? undefined,
			kubeconfigSourceKey, createFiniteReadRequest(scope, "compare"),
		);
		const [leftResult, rightResult] = await Promise.allSettled([
			read(resource),
			read(row),
		]);
		if (current.signal.aborted) return;
		controller = null;
		if ([leftResult, rightResult].some(result => result.status === "rejected" && classifySideError(result) === "cancelled")) {
			reset();
			return;
		}
		const left = judge(focus, leftResult);
		const right = judge(row, rightResult);
		let lines: UnifiedDiffLine[] | null = null;
		if (left.ok && right.ok) {
			lines = buildCompactUnifiedDiff(left.text, right.text).filter((line) => line.type !== "header");
		}
		phase = { kind: "done", left, right, lines };
	}

	function selectRow(value: string) {
		reset();
		selectedKey = value;
	}

	function closeComparison() {
		reset();
		open = false;
		filter = "";
		selectedKey = null;
	}

	// Watch updates replace row objects even when the compared identities are unchanged.
	const targetUid = $derived(selectedRow ? selectedRow.uid ?? "" : null);
	const listedUid = $derived(open ? candidates.find(row => resourceKey(row) === resourceKey(resource))?.uid : undefined);
	$effect(() => {
		listedUid;
		if (targetUid === null && selectedKey) selectedKey = null;
		reset();
	});

	$effect(() => () => cancel());

	const diffChanged = $derived(
		phase.kind === "done" && phase.lines !== null && phase.lines.some((line) => line.type === "add" || line.type === "remove"),
	);
</script>

{#snippet sideHeader(label: string, state: SideState)}
	<div class="min-w-0 space-y-0.5 rounded-md border p-2 text-xs">
		<div class="font-medium text-foreground">{label}</div>
		<div class="break-all text-muted-foreground">{state.row.cluster} · {state.ok ? state.side.apiVersion : state.row.apiVersion ?? ""} {state.row.kind}</div>
		<div class="break-all text-muted-foreground">{state.row.namespace ?? "cluster-scoped"} / {state.row.name}</div>
		{#if state.ok}
			<div class="break-all font-mono text-[0.7rem] text-muted-foreground">UID {state.side.uid}</div>
			<div class="text-muted-foreground">Read {state.side.readAt}</div>
		{:else}
			<div class="text-destructive">{failureText[state.failure]}</div>
		{/if}
	</div>
{/snippet}

{#if !open}
	<Button size="sm" variant="outline" class="mb-3" onclick={() => (open = true)}>Compare resources</Button>
{:else}
	<div class="mb-3 min-w-0 space-y-3 border-b pb-3">
		{#if rows.length > 50 || filter}
			<input class="w-full rounded-md border bg-background px-2 py-1 text-sm" aria-label="Filter comparison resources" placeholder="Filter by context, namespace or name" bind:value={filter} oninput={() => selectRow("")} />
			<p class="text-xs text-muted-foreground">Showing {visible.length} of {matches.length} matches</p>
		{/if}
		<div class="flex flex-wrap items-end gap-2">
			<div class="flex min-w-0 flex-col gap-1">
				<span class="text-xs text-muted-foreground">Compare with</span>
				<Select
					value={selectedKey ?? undefined}
					items={selectItems}
					onValueChange={(value: string) => selectRow(value)}
				>
					<SelectTrigger class="h-8 w-80 max-w-full" aria-label="Compare with">
						<SelectValue placeholder={visible.length ? "Choose a copy" : "No other loaded copies"} />
					</SelectTrigger>
					<SelectContent>
						<SelectGroup>
							{#each visible as row (resourceKey(row))}
								<SelectItem value={resourceKey(row)}>{compareOptionLabel(row)}</SelectItem>
							{/each}
						</SelectGroup>
					</SelectContent>
				</Select>
			</div>
			{#if phase.kind === "done"}
				<Button size="sm" disabled={!selectedRow} onclick={compare}>Refresh comparison</Button>
			{:else}
				<Button size="sm" disabled={!selectedRow || phase.kind === "loading"} onclick={compare}>Compare</Button>
			{/if}
			<Button variant="ghost" size="sm" onclick={closeComparison}>Close comparison</Button>
		</div>

		{#if compared}
			{#key compared}
				<DeliveryCompare {client} left={compared.left} right={compared.right} {kubeconfigSourceKey} {onInspect} />
				{#if canFollowRequest(compared.left) && canFollowRequest(compared.right)}
					<PathCompare {client} left={compared.left} right={compared.right} {kubeconfigSourceKey} />
				{/if}
			{/key}
		{/if}
		{#if phase.kind === "loading"}
			<p class="text-sm text-muted-foreground">Reading both copies…</p>
		{:else if phase.kind === "done"}
			<div class="grid gap-2 @min-[38rem]:grid-cols-2">
				{@render sideHeader("This copy", phase.left)}
				{@render sideHeader("Selected copy", phase.right)}
			</div>
			{#if phase.lines === null}
				<p class="text-sm text-muted-foreground">No diff. One or both copies are unavailable.</p>
			{:else if !diffChanged}
				<p class="text-sm text-muted-foreground">No differences after normalization.</p>
			{:else}
				<pre class="max-h-96 overflow-auto rounded-md border p-2 text-xs leading-5">{#each phase.lines as line}<span class={diffLineClassName(line.type)}>{line.text}{"\n"}</span>{/each}</pre>
			{/if}
			<p class="text-xs text-muted-foreground">
				Excludes status, volatile metadata and the last-applied annotation. Owner UIDs are retained.
			</p>
		{:else if !selectedRow}
			<p class="text-sm text-muted-foreground">{rows.length ? "Choose another loaded resource to compare." : "Load another " + resource.kind + " in this workspace to compare."}</p>
		{/if}
	</div>
{/if}
