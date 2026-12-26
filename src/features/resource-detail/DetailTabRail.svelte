<script lang="ts">
	import { ChevronLeft, ChevronRight } from "lucide-svelte";
	import { Button, TabsList, TabsTrigger } from "@/components/ui/svelte";

	/** The tabs of the detail panel. The flags name the ones that not every object has. */
	let { activeTab, logs, exec, portForward, revisions, argo }: {
		activeTab: string;
		logs: boolean;
		exec: boolean;
		portForward: boolean;
		revisions: boolean;
		argo: boolean;
	} = $props();

	let tabRail: HTMLDivElement;
	let railWidth = $state(0);
	let tabsWidth = $state(0);
	let viewportWidth = $state(0);
	let railOffset = $state(0);
	const overflow = $derived(tabsWidth > railWidth);
	const atStart = $derived(railOffset <= 0);
	const atEnd = $derived(railOffset + viewportWidth >= tabsWidth - 1);
	function scrollTabs(direction: -1 | 1) {
		if (direction < 0 ? atStart : atEnd) return;
		tabRail.scrollBy({ left: direction * Math.max(80, railWidth - 120) });
	}
	$effect(() => {
		if (!activeTab || !viewportWidth || !tabsWidth) return;
		const selected = tabRail.querySelector<HTMLElement>('[role="tab"][aria-selected="true"]');
		if (!selected) return;
		const rail = tabRail.getBoundingClientRect();
		const tab = selected.getBoundingClientRect();
		if (tab.left < rail.left) tabRail.scrollLeft += tab.left - rail.left;
		else if (tab.right > rail.right) tabRail.scrollLeft += tab.right - rail.right;
	});
</script>

<div class="flex min-w-0 shrink-0 items-center" bind:clientWidth={railWidth}>
	{#if overflow}
		<Button size="icon-sm" variant="ghost" aria-label="Scroll tabs left"
			aria-disabled={atStart} onclick={() => scrollTabs(-1)}><ChevronLeft /></Button>
	{/if}
	<div class="min-w-0 flex-1 overflow-x-auto overflow-y-hidden pb-1" bind:this={tabRail} bind:clientWidth={viewportWidth}
		onscroll={() => (railOffset = tabRail.scrollLeft)}>
		<div class="w-max" bind:clientWidth={tabsWidth}>
			<TabsList variant="line" class="justify-start">
				<TabsTrigger value="details">Details</TabsTrigger>
				<TabsTrigger value="events">Events</TabsTrigger>
				{#if logs}<TabsTrigger value="logs">Logs</TabsTrigger>{/if}
				{#if exec}<TabsTrigger value="exec">Exec</TabsTrigger>{/if}
				{#if portForward}<TabsTrigger value="portForward">Forward</TabsTrigger>{/if}
				{#if revisions}<TabsTrigger value="revisions">Revisions</TabsTrigger>{/if}
				{#if argo}<TabsTrigger value="argo">Argo CD</TabsTrigger>{/if}
				<TabsTrigger value="operations">Actions</TabsTrigger>
				<TabsTrigger value="yaml">YAML</TabsTrigger>
			</TabsList>
		</div>
	</div>
	{#if overflow}
		<Button size="icon-sm" variant="ghost" aria-label="Scroll tabs right"
			aria-disabled={atEnd} onclick={() => scrollTabs(1)}><ChevronRight /></Button>
	{/if}
</div>
