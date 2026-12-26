<script lang="ts">
	import { ChevronDown, PanelBottomOpen, TerminalSquare } from "lucide-svelte";
	import {
		Alert,
		AlertDescription,
		AlertTitle,
		Button,
		buttonClass,
		Empty,
		EmptyContent,
		EmptyDescription,
		EmptyHeader,
		EmptyMedia,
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
		onDebugContainer,
	}: {
		resource: ResourceSummary;
		podUid?: string;
		containers: ContainerStatusRow[];
		selectedContainer: string;
		kubeconfigSourceKey?: string;
		/** Opens the form that adds a debug container. */
		onDebugContainer: () => void;
	} = $props();

	let menuOpen = $state(false);

	const isPod = $derived(resource.kind === "Pod" && Boolean(resource.namespace));
	const docked = $derived(
		sessionDock.tabs.filter(
			(tab) =>
				tab.resource.cluster === resource.cluster &&
				tab.resource.namespace === resource.namespace &&
				tab.resource.name === resource.name,
		),
	);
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
	<Empty class="min-h-72 flex-1 border border-dashed">
		<EmptyHeader>
			<EmptyMedia variant="icon"><TerminalSquare /></EmptyMedia>
			<EmptyTitle>
				{docked.length === 0 ? "No exec sessions" : `${docked.length} exec ${docked.length === 1 ? "session" : "sessions"} in the dock`}
			</EmptyTitle>
			<EmptyDescription>
				Open a shell inside this Pod. It runs in the dock below until you close it or leave this workspace.
			</EmptyDescription>
		</EmptyHeader>
		<EmptyContent>
			<div class="flex flex-wrap items-center justify-center gap-1.5">
				<Button onclick={() => openSession(defaultContainer, ["/bin/sh"])}>
					<TerminalSquare data-icon="inline-start" />
					Open /bin/sh in {containerLabel(defaultContainer)}
				</Button>
				<Popover bind:open={menuOpen}>
					<PopoverTrigger class={buttonClass({ variant: "outline" })}>
						Other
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
				{#if latest}
					<Button variant="outline" onclick={() => sessionDock.show(latest.key)}>
						<PanelBottomOpen data-icon="inline-start" />
						Show in dock
					</Button>
				{/if}
			</div>
			<p class="flex flex-wrap items-center justify-center gap-1 text-xs text-muted-foreground">
				No shell in this container?
				<Button variant="link" size="sm" class="px-1 text-foreground underline" onclick={onDebugContainer}>Debug container…</Button>
			</p>
		</EmptyContent>
	</Empty>
{/if}
