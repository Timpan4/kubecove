<script lang="ts">
	import { Button } from "@/components/ui/svelte";
	import { ChevronDown, ChevronRight, Table2 } from "lucide-svelte";
	import { getResourceKindVisual } from "@/app/svelte/resourceVisuals";
	import type { MapGroups } from "./resourceBrowserGroups.svelte";
	import { groupNotes, namespaceLabel, namespaceWorkloads, OTHER, OTHER_WORKLOAD, type NamespaceGroup, type TopologyGroups, type WorkloadGroup } from "./topology-groups";

	const { map, groups }: { map: MapGroups; groups: TopologyGroups } = $props();

	type Row = { key: string; group: NamespaceGroup; workload?: WorkloadGroup };
	const ROW_HEIGHT = 34;
	const OVERSCAN = 4;
	let scroll = $state(0);
	let height = $state(0);
	const rows = $derived.by((): Row[] => {
		const { openNamespace } = map;
		return groups.namespaces.flatMap((group): Row[] => {
			const row: Row = { key: `n:${group.namespace ?? ""}`, group };
			if (group.namespace !== openNamespace) return [row];
			const workloads = namespaceWorkloads(groups, group.namespace);
			return [row, ...workloads.map((workload) => ({ key: `w:${workload.head}`, group, workload }))];
		});
	});
	const first = $derived(Math.max(0, Math.min(Math.floor(scroll / ROW_HEIGHT), rows.length - 1) - OVERSCAN));
	const shown = $derived(rows.slice(first, first + Math.ceil(height / ROW_HEIGHT) + 2 * OVERSCAN));
	const summary = $derived([
		`${groups.totalObjects} ${groups.totalObjects === 1 ? "object" : "objects"}`,
		groups.totalHidden ? `${groups.totalHidden} hidden by filters` : "",
		groups.denied ? `${groups.denied} ${groups.denied === 1 ? "kind" : "kinds"} denied in every namespace` : "",
		map.stale ? "last observed state" : "",
	].filter(Boolean).join(" · "));
	const nodeId = (head: number) => groups.index.topology.nodes[head].id;
	const drawn = $derived(map.branch !== null);

	function openRow({ group, workload }: Row) {
		const namespace = namespaceLabel(group.namespace);
		if (!workload) map.openInTable({ namespace: group.namespace, workload: null }, namespace);
		else map.openInTable(
			{ namespace: group.namespace, workload: workload.head === OTHER ? OTHER_WORKLOAD : nodeId(workload.head) },
			`${namespace} / ${workload.name}`,
		);
	}
</script>

<div class={drawn ? "flex max-h-[40%] min-h-0 shrink-0 flex-col border-b" : "flex min-h-0 flex-1 flex-col"} data-topology-groups>
	<p class="shrink-0 border-b px-3 py-1.5 text-label text-muted-foreground" data-topology-groups-summary>
		{summary}{#if !drawn}<span class="sr-only @min-[600px]:not-sr-only"> · Open a namespace and select a workload to draw it.</span>{/if}
	</p>
	<div class="scrollbar-classic min-h-0 flex-1 overflow-y-auto overscroll-contain text-xs" role="group" aria-label="Topology groups"
		bind:clientHeight={height} onscroll={(event) => (scroll = event.currentTarget.scrollTop)}>
		<div style:height={`${rows.length * ROW_HEIGHT}px`} style:padding-top={`${first * ROW_HEIGHT}px`}>
			{#each shown as row (row.key)}
				{@const { group, workload } = row}
				{@const count = workload ?? group}
				{@const label = workload ? workload.name : namespaceLabel(group.namespace)}
				{@const notes = groupNotes(count, map.stale)}
				{@const isSelected = workload !== undefined && workload.head !== OTHER && nodeId(workload.head) === map.branch}
				<div class={isSelected ? "flex h-[34px] items-center gap-1 bg-muted pr-2" : "flex h-[34px] items-center gap-1 pr-2 hover:bg-muted"}
					data-topology-group={workload ? `${group.namespace ?? ""}/${workload.kind ?? ""}/${workload.name}` : (group.namespace ?? "")}>
					{#if !workload}
						{@const isOpen = group.namespace === map.openNamespace}
						{@const Chevron = isOpen ? ChevronDown : ChevronRight}
						<Button variant="ghost" type="button" class="justify-start px-0 py-0 flex h-full min-w-0 flex-1 items-center gap-1.5 pl-3 text-left" aria-expanded={isOpen}
							title={label} onclick={() => map.toggleNamespace(group.namespace)}>
							<Chevron class="size-3.5 shrink-0 text-muted-foreground" />
							<span class="truncate font-semibold">{label}</span>
						</Button>
					{:else if workload.head === OTHER}
						<span class="min-w-0 flex-1 truncate pl-8 text-muted-foreground" title="Resources outside a workload">{label}</span>
					{:else}
						{@const visual = getResourceKindVisual(workload.kind ?? "")}
						{@const KindIcon = visual.icon}
						<Button variant="ghost" type="button" class="justify-start px-0 py-0 flex h-full min-w-0 flex-1 items-center gap-1.5 pl-8 text-left" aria-pressed={isSelected}
							title={`${workload.kind}/${label}`} onclick={() => map.toggleBranch(nodeId(workload.head))}>
							<KindIcon class={"size-3.5 shrink-0 " + visual.className} />
							<span class="truncate">{label}</span>
						</Button>
					{/if}
					{#if notes.length}
						<span class="min-w-0 shrink truncate text-label text-muted-foreground" title={notes.join(" · ")} data-group-notes>{notes.join(" · ")}</span>
					{/if}
					<span class="shrink-0 px-1 tabular-nums" title={`${count.objects} ${count.objects === 1 ? "object" : "objects"} in the table`} data-group-objects>{count.objects}</span>
					<Button variant="ghost" type="button" class="p-0 inline-flex size-6 shrink-0 items-center justify-center rounded-sm text-muted-foreground hover:text-foreground"
						aria-label={`Open ${label} in table`} title={`Open ${label} in table`} onclick={() => openRow(row)}>
						<Table2 class="size-3.5" />
					</Button>
				</div>
			{/each}
		</div>
	</div>
</div>
