<script lang="ts">
	import { ChevronDown, PanelBottomOpen, TerminalSquare } from "lucide-svelte";
	import {
		Alert,
		AlertDescription,
		AlertTitle,
		Button,
		buttonClass,
		Empty,
		EmptyDescription,
		EmptyHeader,
		EmptyTitle,
		Popover,
		PopoverContent,
		PopoverTrigger,
	} from "@/components/ui/svelte";
	import { sessionDock } from "@/features/session-dock/dock.svelte";
	import { settingsStore } from "@/lib/settings-store";
	import type { ResourceSummary } from "@/lib/types";
	import ExecSessionMenu, { type ExecMenuContainer } from "./ExecSessionMenu.svelte";
	import type { ContainerStatusRow } from "./helpers";

	let {
		resource,
		podUid,
		containers,
		selectedContainer,
		kubeconfigSourceKey,
		active,
		onDock,
		onDebugContainer,
	}: {
		resource: ResourceSummary;
		podUid?: string;
		containers: ContainerStatusRow[];
		selectedContainer: string;
		kubeconfigSourceKey?: string;
		active: boolean;
		onDock: () => void;
		onDebugContainer: () => void;
	} = $props();

	let menuOpen = $state(false);

	const isPod = $derived(resource.kind === "Pod" && Boolean(resource.namespace));
	const docked = $derived(
		sessionDock.tabs.filter(
			(tab) =>
				!tab.attach &&
				tab.resource.cluster === resource.cluster &&
				tab.resource.namespace === resource.namespace &&
				tab.resource.name === resource.name &&
				(!podUid || !tab.podUid || tab.podUid === podUid),
		),
	);
	const inline = $derived(active && !sessionDock.collapsed && docked.some(tab => tab.key === sessionDock.activeKey));
	let host = $state<HTMLElement>();
	let docking = false;
	$effect(() => {
		const node = host;
		if (!node || !inline) return;
		const key = sessionDock.activeKey;
		docking = false;
		sessionDock.inlineHost = node;
		return () => {
			if (sessionDock.inlineHost !== node) return;
			sessionDock.inlineHost = null;
			// Teardown reads the previous render. Wait for a tab switch or replacement
			// inspector to settle before collapsing the session we left behind.
			if (!docking) queueMicrotask(() => {
				if (!sessionDock.inlineHost && sessionDock.activeKey === key) sessionDock.collapsed = true;
			});
		};
	});
	const latest = $derived(docked.at(-1));
	const menuContainers = $derived.by((): ExecMenuContainer[] => {
		const appContainers = containers.filter((container) => container.type !== "init");
		const rows = appContainers.length > 0 ? appContainers : containers;
		return rows.length > 0
			? rows.map((container) => ({ name: container.name, restartCount: container.restartCount }))
			: [{ name: "", restartCount: 0 }];
	});
	const defaultContainer = $derived(
		menuContainers.some((container) => container.name === selectedContainer)
			? selectedContainer
			: menuContainers[0].name,
	);
	const sourceLabel = $derived(
		$settingsStore.showKubeconfigSourceLabels ? $settingsStore.kubeconfigSourceLabel || null : null,
	);

	function openSession(container: string, command: string[]) {
		menuOpen = false;
		sessionDock.startExec({ resource, podUid, kubeconfigSourceKey, container, command });
	}

	function containerLabel(name: string): string {
		return name || "default container";
	}
</script>

{#if resource.kind !== "Pod"}
	<Empty class="min-h-32 border border-dashed">
		<EmptyHeader>
			<EmptyTitle>Exec starts from Pods</EmptyTitle>
			<EmptyDescription>Select an exact namespaced Pod before exec.</EmptyDescription>
		</EmptyHeader>
	</Empty>
{:else if !isPod}
	<Alert variant="destructive">
		<AlertTitle>Namespace required</AlertTitle>
		<AlertDescription>Pod exec requires a namespaced Pod target.</AlertDescription>
	</Alert>
{:else}
	<div class="flex flex-wrap items-center gap-1.5">
		{#if !inline}
			<Button onclick={() => openSession(defaultContainer, ["/bin/sh"])}>
				<TerminalSquare data-icon="inline-start" />
				Open /bin/sh in {containerLabel(defaultContainer)}
			</Button>
		{/if}
		<Popover bind:open={menuOpen}>
			<PopoverTrigger class={buttonClass({ variant: "outline" })}>
				{inline ? "New session" : "Other"}
				<ChevronDown data-icon="inline-end" />
			</PopoverTrigger>
			<PopoverContent align="end" class="w-64 p-1">
				<ExecSessionMenu
					podName={resource.name}
					containers={menuContainers}
					{defaultContainer}
					{sourceLabel}
					onOpen={openSession}
				/>
			</PopoverContent>
		</Popover>
		{#if inline}
			<Button variant="outline" onclick={() => { docking = true; onDock(); }}><PanelBottomOpen /> Dock</Button>
		{:else if latest}
			<Button variant="outline" onclick={() => sessionDock.show(latest.key)}>
				<PanelBottomOpen data-icon="inline-start" />
				In inspector
			</Button>
		{/if}
		<Button variant="ghost" size="sm" onclick={onDebugContainer}>Debug container…</Button>
	</div>
	{#if inline}
		<div bind:this={host} class="mt-3 flex min-h-48 min-w-0 flex-1 flex-col"></div>
	{/if}
{/if}
