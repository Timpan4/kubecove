<script lang="ts">
	import "@xterm/xterm/css/xterm.css";

	import { useQueryClient } from "@tanstack/svelte-query";
	import { onMount, tick, untrack } from "svelte";
	import { ChevronDown, ChevronUp, Play, RefreshCw, RotateCcw, Square, X } from "lucide-svelte";
	import { Button } from "@/components/ui/svelte";
	import LogSessionView from "@/features/resource-detail/LogSessionView.svelte";
	import { podExecCommandLabel } from "@/features/live-sessions";
	import type { TauriClient } from "@/lib/tauri";
	import { type ExecDockTab, hasSession, type LogDockTab, sessionDock as dock } from "./dock.svelte";
	import { DOCK_MAX_SIZE, DOCK_MIN_SIZE, dockSizeFromKey, dockSizeFromPointer } from "./dockSize";
	import ExecSessionTerminal from "./ExecSessionTerminal.svelte";
	import { POD_STATE_LABELS, POD_STATE_NOTES, readPodState } from "./podIdentity";

	const POD_CHECK_INTERVAL = 10_000;
	const POD_TAIL = 6;

	let { client }: { client: TauriClient } = $props();

	const queryClient = useQueryClient();
	let section = $state<HTMLElement | null>(null);
	let checkingRestart = $state<number | null>(null);
	let tabStrip = $state<HTMLElement | null>(null);
	let stopResize: (() => void) | null = null;
	// Move the mounted terminal as a unit. Recreating it would stop its session.
	$effect(() => {
		const node = section;
		const host = dock.inlineHost;
		if (!node || !host) return;
		const home = document.createComment("session dock");
		node.before(home);
		host.append(node);
		return () => home.replaceWith(node);
	});

	const active = $derived(dock.active);
	const activeLogs = $derived(dock.activeLogs);
	const podState = $derived((active ?? activeLogs)?.podState);
	const note = $derived(podState ? POD_STATE_NOTES.get(podState) : undefined);
	const strip = $derived([
		...dock.tabs.map((tab) => ({
			key: tab.key,
			title: tabLabel(tab),
			target: tabTarget(tab),
			podLabel: podLabel(tab),
			status: tab.status,
			dot: statusDotClass(tab.status),
			tooltip: `${tab.attach ? "Attached" : podExecCommandLabel(tab.command)} in ${tabTarget(tab)} / ${containerLabel(tab.container)}`,
			close: hasSession(tab) ? (tab.attach ? "Detach and close" : "Stop and close") : "Close",
			name: tab.resource.name,
			closeDisabled: dock.stoppingForLeave.has(tab.key),
		})),
		...dock.logs.map((tab) => {
			const { session } = tab;
			const { resource } = session.source;
			const title = session.container ? `logs · ${session.container}` : "logs";
			const target = session.isPod
				? tabTarget({ resource })
				: `${resource.cluster} / ${resource.namespace} / ${resource.kind} ${resource.name}`;
			return {
				key: tab.key,
				title,
				target,
				podLabel: podLabel(tab),
				status: logStatus(tab),
				dot: logDotClass(tab),
				tooltip: `Logs of ${target}${session.container ? ` / ${session.container}` : ""}`,
				close: session.ended ? "Close" : "Stop and close",
				name: resource.name,
				closeDisabled: false,
			};
		}),
	]);

	onMount(() => () => stopResize?.());

	function revealActiveTab() {
		activeTabButton()?.parentElement?.scrollIntoView({ block: "nearest", inline: "nearest" });
	}
	$effect(() => {
		void dock.activeKey;
		void (dock.tabs.length + dock.logs.length);
		revealActiveTab();
	});
	$effect(() => {
		if (!tabStrip) return;
		const resize = new ResizeObserver(revealActiveTab);
		resize.observe(tabStrip);
		return () => resize.disconnect();
	});
	// A wheel without a horizontal axis reaches the tabs that do not fit too.
	function scrollTabs(event: WheelEvent) {
		if (tabStrip && event.deltaX === 0) tabStrip.scrollLeft += event.deltaY;
	}

	// A closed session says nothing about its Pod, so read the Pod once it ends.
	const checking = new Set<object>();
	$effect(() => {
		for (const tab of dock.tabs) {
			if (!hasSession(tab) && tab.podState === null) untrack(() => void checkPod(tab));
		}
		for (const tab of dock.logs) {
			if (tab.session.ended && tab.podState === null) untrack(() => void checkLogPod(tab));
		}
	});
	// A controller often creates the replacement after the old session closes.
	$effect(() => {
		const tab = active;
		if (!tab || dock.collapsed || hasSession(tab)) return;
		const timer = setInterval(() => void checkPod(tab), POD_CHECK_INTERVAL);
		return () => clearInterval(timer);
	});
	$effect(() => {
		const tab = activeLogs;
		if (!tab || dock.collapsed || !tab.session.ended) return;
		const timer = setInterval(() => void checkLogPod(tab), POD_CHECK_INTERVAL);
		return () => clearInterval(timer);
	});
	$effect(() => {
		if (dock.focusKey === null) return;
		dock.focusKey = null;
		activeTabButton()?.focus();
	});

	async function checkPod(tab: ExecDockTab) {
		const start = tab.startKey;
		if (tab.podState === "replaced" || checking.has(start)) return;
		checking.add(start);
		const state = await readPodState(client, queryClient, tab);
		checking.delete(start);
		if (tab.startKey === start && !hasSession(tab)) tab.podState = state;
	}

	async function checkLogPod(tab: LogDockTab) {
		const { session } = tab;
		if (!session.isPod || tab.podState === "replaced" || checking.has(session)) return;
		checking.add(session);
		const { resource, kubeconfigSourceKey } = session.source;
		const state = await readPodState(client, queryClient, { resource, podUid: session.startedUid, kubeconfigSourceKey });
		checking.delete(session);
		if (session.ended) tab.podState = state;
	}

	/** Restart names the Pod, and only the Pod the session started in may receive it. */
	async function restart(tab: ExecDockTab) {
		if (checkingRestart !== null) return;
		checkingRestart = tab.key;
		const state = await readPodState(client, queryClient, tab);
		checkingRestart = null;
		if (!dock.tabs.some((candidate) => candidate.key === tab.key)) return;
		if (state === "current") dock.restart(tab);
		else if (!hasSession(tab)) tab.podState = state;
	}

	function containerLabel(name: string): string {
		return name || "default container";
	}

	function tabLabel(tab: ExecDockTab): string {
		if (tab.attach) return `debug · ${tab.container}`;
		return `${tab.command[0].split("/").pop()} · ${tab.container || "default"}`;
	}

	function tabTarget({ resource }: Pick<ExecDockTab, "resource">): string {
		return `${resource.cluster} / ${resource.namespace} / ${resource.name}`;
	}

	function podLabel(tab: Pick<ExecDockTab, "podState">): string {
		const label = tab.podState && POD_STATE_LABELS.get(tab.podState);
		return label ? ` (${label})` : "";
	}

	function statusDotClass(status: ExecDockTab["status"]): string {
		if (status === "running") return "bg-emerald-500";
		if (status === "starting" || status === "connecting") return "bg-amber-500";
		if (status === "error") return "bg-red-500";
		return "bg-muted-foreground/60";
	}

	function logStatus({ session }: LogDockTab): string {
		return session.paused ? "paused" : session.stateLabel.toLowerCase();
	}

	function logDotClass({ session }: LogDockTab): string {
		if (session.paused || session.status === "connecting" || session.status === "reconnecting") return "bg-amber-500";
		if (session.status === "connected" && !session.nothingSelected) return "bg-emerald-500";
		if (session.status === "error") return "bg-red-500";
		return "bg-muted-foreground/60";
	}

	function startResize(event: PointerEvent) {
		if (!section) return;
		event.preventDefault();
		stopResize?.();
		const { bottom } = section.getBoundingClientRect();
		const move = (moveEvent: PointerEvent) => {
			dock.size = dockSizeFromPointer(bottom, moveEvent.clientY, window.innerHeight);
		};
		const end = () => stopResize?.();
		window.addEventListener("pointermove", move);
		window.addEventListener("pointerup", end);
		window.addEventListener("pointercancel", end);
		stopResize = () => {
			window.removeEventListener("pointermove", move);
			window.removeEventListener("pointerup", end);
			window.removeEventListener("pointercancel", end);
			stopResize = null;
		};
	}

	function resizeWithKey(event: KeyboardEvent) {
		const next = dockSizeFromKey(dock.size, event.key);
		if (next === null) return;
		event.preventDefault();
		dock.size = next;
	}

	function activeTabButton() {
		return section?.querySelector<HTMLElement>('[data-dock-tab][aria-pressed="true"]');
	}

	// Collapsing hides the terminal. Keep focus in the dock, so its keys still work.
	function toggle() {
		dock.collapsed = !dock.collapsed;
		if (dock.collapsed) activeTabButton()?.focus();
	}

	// The shell receives Tab, so the terminal needs another key that leaves it.
	async function switchFocus(event: KeyboardEvent) {
		if (event.key !== "F6" || !event.ctrlKey || dock.activeKey === null) return;
		event.preventDefault();
		event.stopPropagation();
		const tabButton = activeTabButton();
		if (document.activeElement !== tabButton && !dock.collapsed) {
			tabButton?.focus();
			return;
		}
		dock.collapsed = false;
		await tick();
		if (active) dock.terminals[active.key]?.focus();
		else section?.querySelector<HTMLElement>('[data-dock-logs="active"] input[aria-label="Filter log lines"]')?.focus();
	}
</script>

<section
	bind:this={section}
	aria-label="Session dock"
	class={["flex min-h-0 min-w-0 shrink-0 flex-col border-t bg-surface-1", dock.inlineHost && "flex-1"]}
	style={dock.inlineHost || dock.collapsed ? undefined : `height: max(10rem, ${dock.size}vh);`}
	onkeydowncapture={switchFocus}
>
	{#if !dock.inlineHost && !dock.collapsed}
		<!-- svelte-ignore a11y_no_noninteractive_tabindex, a11y_no_noninteractive_element_interactions -->
		<div
			role="separator"
			aria-label="Resize session dock"
			aria-orientation="horizontal"
			aria-valuemin={DOCK_MIN_SIZE}
			aria-valuemax={DOCK_MAX_SIZE}
			aria-valuenow={Math.round(dock.size)}
			tabindex="0"
			class="flex h-2 shrink-0 cursor-row-resize touch-none items-center justify-center outline-none hover:bg-border/50 focus-visible:bg-border/50"
			onpointerdown={startResize}
			onkeydown={resizeWithKey}
		>
			<div class="h-1 w-8 rounded-full bg-border opacity-70"></div>
		</div>
	{/if}
	<div class="flex h-11 shrink-0 items-stretch gap-1 border-b pr-1.5 pl-1">
		<div
			bind:this={tabStrip}
			role="group"
			aria-label="Dock tabs"
			onwheel={scrollTabs}
			class="flex min-w-0 flex-1 items-stretch overflow-x-auto overflow-y-hidden [scrollbar-width:none] [&::-webkit-scrollbar]:hidden"
		>
			{#each strip as tab (tab.key)}
				{@const selected = tab.key === dock.activeKey}
				<div
					class="relative flex max-w-[min(24rem,100%)] shrink-0 items-center gap-1 pr-1 pl-2 text-xs {selected
						? 'text-foreground after:absolute after:inset-x-1.5 after:bottom-0 after:h-0.5 after:rounded-full after:bg-foreground'
						: 'text-muted-foreground hover:text-foreground'}"
				>
					<button
						type="button"
						data-dock-tab
						aria-pressed={selected}
						aria-label={`${tab.target}${tab.podLabel} · ${tab.title}, ${tab.status}`}
						title={tab.tooltip}
						class="flex min-w-0 cursor-pointer items-center gap-2 rounded-sm text-left outline-none focus-visible:ring-2 focus-visible:ring-ring/40"
						onclick={() => dock.show(tab.key)}
					>
						<span class="size-[7px] shrink-0 rounded-full {tab.dot}"></span>
						<span class="flex min-w-0 flex-col">
							<span class="truncate font-medium">{tab.title}{tab.podLabel}</span>
							<!-- Pods of one workload differ only in the end of their name. -->
							<span class="flex min-w-0 text-label text-muted-foreground">
								<span class="truncate">{tab.target.slice(0, -POD_TAIL)}</span>
								<span class="shrink-0">{tab.target.slice(-POD_TAIL)}</span>
							</span>
						</span>
					</button>
					<Button
						variant="ghost"
						size="icon-xs"
						class="shrink-0 text-muted-foreground"
						aria-label={`${tab.close} ${tab.name} · ${tab.title}`}
						title={tab.close}
						disabled={tab.closeDisabled}
						onclick={() => dock.close(tab.key)}
					>
						<X />
					</Button>
				</div>
			{/each}
		</div>
		<div class="flex shrink-0 items-center gap-1">
			{#if active && !dock.collapsed}
				<span class="mr-1 inline-flex items-center gap-1.5 text-xs whitespace-nowrap">
					<span class="size-[7px] shrink-0 rounded-full {statusDotClass(active.status)}"></span>
					{active.status}
				</span>
				<Button
					variant="ghost"
					size="icon-sm"
					class="text-muted-foreground"
					aria-label="Clear terminal"
					title="Clear terminal"
					onclick={() => dock.terminals[active.key]?.clear()}
				>
					<RotateCcw />
				</Button>
				{#if !dock.stoppingForLeave.has(active.key) && hasSession(active)}
					<Button
						variant="ghost"
						size="icon-sm"
						class="text-destructive hover:text-destructive"
						aria-label={active.attach ? "Detach" : "Stop session"}
						title={active.attach ? "Detach. The shell keeps running." : "Stop session"}
						onclick={() => void dock.stop(active)}
					>
						<Square />
					</Button>
				{:else if !dock.stoppingForLeave.has(active.key) && active.podState !== "replaced" && active.podState !== "gone"}
					<Button
						variant="ghost"
						size="icon-sm"
						class="text-muted-foreground"
						aria-label={active.attach
							? `Attach to ${active.container} of ${tabTarget(active)} again`
							: `Restart ${podExecCommandLabel(active.command)} in ${containerLabel(active.container)} of ${tabTarget(active)}`}
						title="Restart session"
						disabled={checkingRestart !== null}
						onclick={() => void restart(active)}
					>
						<Play />
					</Button>
				{/if}
			{:else if activeLogs && !dock.collapsed && activeLogs.session.ended && !activeLogs.session.snapshot && podState !== "replaced" && podState !== "gone"}
				<Button
					variant="ghost"
					size="icon-sm"
					class="text-muted-foreground"
					aria-label="Reconnect logs"
					title="Reconnect logs"
					onclick={() => activeLogs.session.reconnect()}
				>
					<RefreshCw />
				</Button>
			{/if}
			{#if !dock.inlineHost}
				<Button
					variant="ghost"
					size="icon-sm"
					class="text-muted-foreground"
					aria-label={dock.collapsed ? "Expand session dock" : "Collapse session dock"}
					title={dock.collapsed ? "Expand session dock" : "Collapse session dock"}
					aria-expanded={!dock.collapsed}
					onclick={toggle}
				>
					{#if dock.collapsed}<ChevronUp />{:else}<ChevronDown />{/if}
				</Button>
			{/if}
		</div>
	</div>
	{#if note && !dock.collapsed}
		<p role="status" class="shrink-0 border-b px-3 py-1.5 text-xs text-muted-foreground">{note}</p>
	{/if}
	<div class="relative min-h-0 flex-1 overflow-hidden bg-[#101113]" class:hidden={dock.collapsed}>
		{#each dock.tabs as tab (tab.key)}
			<ExecSessionTerminal
				bind:this={dock.terminals[tab.key]}
				startKey={tab.startKey}
				bind:sessionId={tab.sessionId}
				bind:status={tab.status}
				{client}
				resource={tab.resource}
				podUid={tab.podUid}
				kubeconfigSourceKey={tab.kubeconfigSourceKey}
				container={tab.container}
				command={tab.command}
				attach={tab.attach}
				visible={!dock.collapsed && tab.key === dock.activeKey}
			/>
		{/each}
		{#each dock.logs as tab (tab.key)}
			{@const visible = !dock.collapsed && tab.key === dock.activeKey}
			<div
				data-dock-logs={visible ? "active" : "hidden"}
				class="absolute inset-0 flex flex-col overflow-y-auto bg-surface-1 p-2"
				class:hidden={!visible}
			>
				<LogSessionView session={tab.session} active={visible} />
			</div>
		{/each}
	</div>
</section>
