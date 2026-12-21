<script lang="ts">
	import { ChevronDown, ChevronUp } from "lucide-svelte";
	import { getResourceKindVisual } from "@/app/svelte/resourceVisuals";
	import type { ResourceSummary } from "@/lib/types";
	import type { TopologyGraph } from "./topology-graph";
	import { usageForConsumer } from "./topology-references";

	const { graph, target, onNodeSelect }: {
		graph: TopologyGraph;
		target: string;
		onNodeSelect: (id: string, resource: ResourceSummary | null) => void;
	} = $props();
	const users = $derived(graph.references?.consumers.get(target));
	let open = $state(false);
	let scroll = $state(0);
	let menu = $state<HTMLDivElement>();
	let toggle = $state<HTMLButtonElement>();
	const ids = $derived(open && users ? Array.from(users.keys()) : []);
	const rowHeight = 34;
	const first = $derived(Math.max(0, Math.floor(scroll / rowHeight) - 1));
	const Icon = $derived(open ? ChevronDown : ChevronUp);
	function close() {
		open = false;
		scroll = 0;
	}
</script>

<svelte:window onpointerdown={e => { if (open && !menu?.contains(e.target as Node)) close(); }}
	onkeydown={e => { if (open && e.key === "Escape") { e.stopPropagation(); close(); toggle?.focus(); } }} />

{#if users?.size}
	<div data-map-consumers class="relative z-10 shrink-0 border-t text-xs" bind:this={menu}>
		<button type="button" class="flex h-7 items-center gap-1.5 px-3 font-semibold hover:bg-muted" bind:this={toggle}
			aria-expanded={open} onclick={() => { if (open) close(); else open = true; }}>
			<Icon class="size-3.5 text-muted-foreground" />
			Used by {users.size} {users.size === 1 ? "workload" : "workloads"}
		</button>
		{#if open}
			<div class="absolute bottom-full left-2 max-h-[172px] w-[440px] max-w-[calc(100%-1rem)] overflow-y-auto overscroll-contain rounded-lg border bg-card shadow-lg"
				onscroll={e => scroll = e.currentTarget.scrollTop}>
				<div style:height={ids.length * rowHeight + "px"} style:padding-top={first * rowHeight + "px"}>
					{#each ids.slice(first, first + 8) as id (id)}
						{@const node = graph.nodesById.get(id)}
						{#if node}
							{@const visual = getResourceKindVisual(node.kind)}
							{@const KindIcon = visual.icon}
							<button type="button" class="flex h-[34px] w-full items-center gap-2 px-2.5 hover:bg-muted focus-visible:bg-muted"
								title={node.kind + "/" + node.name} onclick={() => { close(); onNodeSelect(id, node.summary); }}>
								<KindIcon class={"size-3.5 shrink-0 " + visual.className} />
								<span class="flex-1 truncate text-left font-semibold">{node.name}</span>
								<span class="truncate text-muted-foreground">{usageForConsumer(graph.references, target, id)}</span>
							</button>
						{/if}
					{/each}
				</div>
			</div>
		{/if}
	</div>
{/if}
