<script lang="ts">
	import {
		ArrowDown,
		ArrowDownUp,
		ArrowUp,
		Copy,
		Download,
		ChevronsUpDown,
		PanelBottomOpen,
		RefreshCw,
		Pause,
		Play,
		RotateCcw,
		Search,
		WrapText,
	} from "lucide-svelte";
	import { SvelteSet } from "svelte/reactivity";
	import FriendlyError from "@/components/FriendlyError.svelte";
	import { formatExactTimeOnly } from "@/components/timestamp-format";
	import {
		Button,
		Empty,
		EmptyDescription,
		EmptyHeader,
		EmptyTitle,
		Input,
		Select,
		SelectContent,
		SelectGroup,
		SelectItem,
		SelectTrigger,
		SelectValue,
		Spinner,
	} from "@/components/ui/svelte";
	import { loadingDelay } from "@/lib/loading-delay.svelte";
	import type { LogLayout } from "@/lib/settings";
	import { settingsStore } from "@/lib/settings-store";
	import LogEntry from "./LogEntry.svelte";
	import type { LogStreamStatus, ParsedLogLine } from "./log-helpers";
	import type { LogLevel } from "./log-structure";
	import LogSources from "./LogSources.svelte";
	import { logSourceNotices, reusedPodNames } from "./log-sources";
	import LogWindow from "./LogWindow.svelte";
	import { downloadLogView, logViewText } from "./log-view";
	import type { LogSourceSelection, LogSourcesMessage, LogTimeRange, ResourceSummary } from "@/lib/types";

	const levelChips: { level: LogLevel; label: string; activeClass: string }[] = [
		{
			level: "error",
			label: "ERR",
			activeClass: "border-red-500/45 bg-red-500/10 text-red-600 dark:text-red-400",
		},
		{
			level: "warn",
			label: "WRN",
			activeClass: "border-amber-500/45 bg-amber-500/10 text-amber-700 dark:text-amber-400",
		},
		{
			level: "info",
			label: "INF",
			activeClass: "border-sky-500/45 bg-sky-500/10 text-sky-700 dark:text-sky-300",
		},
		{
			level: "debug",
			label: "DBG",
			activeClass: "border-border bg-muted text-foreground/80",
		},
	];

	let {
		active,
		isPod,
		isAggregate,
		containerOptions,
		selectedContainer = $bindable(""),
		logStatus,
		logMessage,
		logError,
		stateLabel,
		nothingSelected,
		logFilter = $bindable(""),
		logFilterTerm,
		logWrapLines = $bindable(true),
		logLatestFirst = $bindable(false),
		logLayout,
		lineCount,
		keptLines,
		onClear,
		logViewport = $bindable<HTMLElement | null>(null),
		logTailLines = $bindable(200),
		logSinceSeconds = $bindable<number | undefined>(undefined),
		previous = $bindable(false),
		timeRange = $bindable(),
		onReload,
		sources,
		selection,
		dropped,
		pausedDrops,
		target,
		onSelectSources,
		logPaused,
		pendingCount,
		onTogglePause,
		unseenCount,
		onJumpToLatest,
		hiddenLevels,
		levelCounts,
		visibleLogLines,
		formatFullTimestamp,
		formatLogTime,
		onOpenInDock,
	}: {
		active: boolean;
		isPod: boolean;
		isAggregate: boolean;
		containerOptions: string[];
		selectedContainer: string;
		logStatus: LogStreamStatus;
		logMessage: string;
		logError: unknown;
		stateLabel: string;
		nothingSelected: boolean;
		logFilter: string;
		logFilterTerm: string;
		logWrapLines: boolean;
		logLatestFirst: boolean;
		logLayout: LogLayout;
		lineCount: number;
		keptLines: string;
		onClear: () => void;
		logViewport: HTMLElement | null;
		logTailLines: number;
		logSinceSeconds?: number;
		previous: boolean;
		timeRange?: LogTimeRange;
		onReload: () => void;
		sources: LogSourcesMessage | null;
		selection: LogSourceSelection;
		dropped: boolean;
		pausedDrops: number;
		target: ResourceSummary;
		onSelectSources: (selection: LogSourceSelection) => void;
		logPaused: boolean;
		pendingCount: number;
		onTogglePause: () => void;
		unseenCount: number;
		onJumpToLatest: () => void;
		hiddenLevels: SvelteSet<LogLevel>;
		levelCounts: Record<LogLevel, number>;
		visibleLogLines: ParsedLogLine[];
		formatFullTimestamp: (timestamp: string | null | undefined) => string;
		formatLogTime: (timestamp: string | undefined) => string;
		onOpenInDock?: () => void;
	} = $props();

	// Rows the user toggled away from the expand-all state, so either state can be overridden per row.
	const toggledRows = new SvelteSet<string>();
	let expandAll = $state(false);
	let sourcesOpen = $state(false);
	const snapshot = $derived((isPod && previous) || Boolean(timeRange));
	const notices = $derived(logSourceNotices(sources, dropped, pausedDrops, (value) => formatExactTimeOnly(value, timezone, "second") ?? value, timeRange ? logTailLines : undefined));
	const reused = $derived(reusedPodNames(sources?.sources ?? []));
	let exportNotice = $state("");
	let exportVersion = 0;

	$effect(() => {
		if (!exportNotice) return;
		const timer = setTimeout(() => { exportNotice = ""; }, 3000);
		return () => clearTimeout(timer);
	});

	$effect(() => {
		if (logStatus === "connecting" || logStatus === "idle") {
			exportVersion += 1;
			exportNotice = "";
		}
	});

	const hasLevels = $derived(
		levelCounts.error + levelCounts.warn + levelCounts.info + levelCounts.debug > 0,
	);
	const filtering = $derived(Boolean(logFilterTerm) || hiddenLevels.size > 0);
	const statusLabel = $derived(logPaused ? `Paused · ${pendingCount} buffered${pausedDrops > 0 ? `, ${pausedDrops} dropped` : ""}` : stateLabel);
	const timezone = $derived($settingsStore.timestampTimezone);
	const countLabel = $derived(`· ${lineCount} line${lineCount === 1 ? "" : "s"}`);
	const statusDotClass = $derived(
		logPaused
			? "bg-amber-500"
			: logStatus === "connected" && !nothingSelected
				? "bg-emerald-500"
				: logStatus === "error"
					? "bg-red-500"
					: "bg-muted-foreground/50",
	);
	const connecting = loadingDelay(
		() => !logPaused && (logStatus === "connecting" || logStatus === "reconnecting"),
	);

	async function exportView(copy: boolean) {
		if (!visibleLogLines.length) return;
		const version = ++exportVersion;
		try {
			const text = logViewText(visibleLogLines, isAggregate, reused);
			if (copy) await navigator.clipboard.writeText(text);
			else downloadLogView(text);
			if (version === exportVersion) exportNotice = copy ? "Copied visible logs." : "Download requested.";
		} catch {
			if (version === exportVersion) exportNotice = copy ? "Could not copy visible logs." : "Could not download visible logs.";
		}
	}

	function toggleLevel(level: LogLevel) {
		if (hiddenLevels.has(level)) hiddenLevels.delete(level);
		else hiddenLevels.add(level);
	}

	function toggleRow(key: string) {
		if (toggledRows.has(key)) toggledRows.delete(key);
		else toggledRows.add(key);
	}

	function toggleExpandAll() {
		expandAll = !expandAll;
		toggledRows.clear();
	}

	function clearLines() {
		toggledRows.clear();
		onClear();
	}

	function rowKey(line: ParsedLogLine): string {
		return String(line.index);
	}
</script>

{#if !isPod && !isAggregate}
	<Empty class="min-h-32 border border-dashed">
		<EmptyHeader>
			<EmptyTitle>Logs unavailable</EmptyTitle>
			<EmptyDescription>Logs need a Pod, Deployment, StatefulSet, or selector-backed Service.</EmptyDescription>
		</EmptyHeader>
	</Empty>
{:else if isPod && containerOptions.length === 0}
	<Empty class="min-h-32 border border-dashed">
		<EmptyHeader>
			<EmptyTitle>No containers found</EmptyTitle>
			<EmptyDescription>Container status has not loaded for this Pod yet.</EmptyDescription>
		</EmptyHeader>
	</Empty>
{:else}
	<div class="flex min-h-0 flex-1 flex-col gap-1.5">
		<div class="flex shrink-0 flex-wrap items-center gap-1.5">
			{#if isPod}
				<Select
					value={selectedContainer}
					items={containerOptions.map((container: string) => ({
						value: container,
						label: container,
					}))}
					onValueChange={(value: string) => (selectedContainer = value)}
				>
					<SelectTrigger class="h-7 w-40 max-w-64" aria-label="Log container">
						<SelectValue placeholder="Container" />
					</SelectTrigger>
					<SelectContent>
						<SelectGroup>
							{#each containerOptions as container (container)}
								<SelectItem value={container}>{container}</SelectItem>
							{/each}
						</SelectGroup>
					</SelectContent>
				</Select>
			{/if}
			<span data-log-status class="inline-flex max-w-full shrink-0 flex-wrap items-center gap-1.5 whitespace-nowrap text-xs">
				{#if connecting.shown}
					<Spinner class="size-3 shrink-0" />
				{:else}
					<span class="size-[7px] shrink-0 rounded-full {statusDotClass}"></span>
				{/if}
				<span>{statusLabel}</span>
				<span class="text-muted-foreground">{countLabel}</span>
				<span class="border-l pl-1.5 text-muted-foreground">{timezone === "utc" ? "UTC" : "Local time"}</span>
			</span>
			<div class="ml-auto flex max-w-full shrink-0 flex-wrap items-center gap-1.5">
				{#if isAggregate && sources}
					<LogSources report={sources} {selection} service={target.kind === "Service"} onSelect={onSelectSources} bind:open={sourcesOpen} />
				{/if}
				<LogWindow bind:logTailLines bind:logSinceSeconds bind:timeRange {previous} {timezone} />
				{#if snapshot}
					<Button variant="outline" class="shrink-0" onclick={onReload}>
						<RefreshCw data-icon="inline-start" /> Reload
					</Button>
				{:else}
					<Button variant={logPaused ? "default" : "outline"} class="shrink-0" onclick={onTogglePause}>
						{#if logPaused}
							<Play data-icon="inline-start" />
							Resume
						{:else}
							<Pause data-icon="inline-start" />
							Pause
						{/if}
					</Button>
				{/if}
			</div>
		</div>
		<div class="flex shrink-0 flex-wrap items-center gap-1.5">
			{#if isPod}
				<Button
					variant={previous ? "default" : "outline"}
					aria-label="Previous container"
					aria-pressed={previous}
					title="Read the last terminated instance of this container"
					onclick={() => {
						previous = !previous;
						if (previous && !logTailLines) logTailLines = 200;
					}}
				>Previous container</Button>
			{/if}
			<div class="relative flex-[1_1_12rem]">
				<Search
					class="pointer-events-none absolute left-2 top-1/2 size-3 -translate-y-1/2 text-muted-foreground"
				/>
				<Input
					class="h-7 pl-6 pr-16 text-xs"
					bind:value={logFilter}
					placeholder="Filter logs..."
					aria-label="Filter log lines"
				/>
				{#if filtering}
					<span
						class="pointer-events-none absolute right-2 top-1/2 -translate-y-1/2 text-[11px] text-muted-foreground tabular-nums"
					>
						{visibleLogLines.length}/{lineCount}
					</span>
				{/if}
			</div>
			<div class="ml-auto flex flex-wrap items-center gap-1">
				<Button variant="outline" size="icon" aria-label="Copy visible logs" title="Copy visible logs" disabled={!visibleLogLines.length} onclick={() => exportView(true)}>
					<Copy />
				</Button>
				<Button variant="outline" size="icon" aria-label="Download visible logs" title="Download visible logs" disabled={!visibleLogLines.length} onclick={() => exportView(false)}>
					<Download />
				</Button>
				{#if hasLevels}
					<div class="flex gap-1" role="group" aria-label="Filter by level">
						{#each levelChips as chip (chip.level)}
							{@const shown = !hiddenLevels.has(chip.level)}
							<Button
								variant="outline"
								class="gap-1.5 px-1.5 font-mono text-[11px] font-semibold {shown
									? chip.activeClass
									: 'text-muted-foreground/70'}"
								aria-pressed={shown}
								onclick={() => toggleLevel(chip.level)}
							>
								{chip.label}
								<span class="font-normal opacity-85">{levelCounts[chip.level]}</span>
							</Button>
						{/each}
					</div>
				{/if}
				{#if logLayout === "oneLine"}
					<Button
						variant="outline"
						size="icon"
						class={expandAll ? "bg-muted text-foreground" : "text-muted-foreground"}
						aria-pressed={expandAll}
						aria-label={expandAll ? "Collapse all" : "Expand all"}
						title={expandAll ? "Collapse all" : "Expand all"}
						onclick={toggleExpandAll}
					>
						<ChevronsUpDown />
					</Button>
				{:else}
					<Button
						variant="outline"
						size="icon"
						class={logWrapLines ? "bg-muted text-foreground" : "text-muted-foreground"}
						aria-pressed={logWrapLines}
						aria-label="Wrap lines"
						title="Wrap lines"
						onclick={() => (logWrapLines = !logWrapLines)}
					>
						<WrapText />
					</Button>
				{/if}
				<Button
					variant="outline"
					size="icon"
					class={logLatestFirst ? "bg-muted text-foreground" : "text-muted-foreground"}
					aria-pressed={logLatestFirst}
					aria-label={logLatestFirst ? "Latest first" : "Oldest first"}
					title={logLatestFirst ? "Latest first" : "Oldest first"}
					onclick={() => (logLatestFirst = !logLatestFirst)}
				>
					<ArrowDownUp />
				</Button>
				<Button
					variant="outline"
					size="icon"
					class="text-muted-foreground"
					aria-label="Clear"
					title="Clear"
					onclick={clearLines}
				>
					<RotateCcw />
				</Button>
				{#if onOpenInDock}
					<Button
						variant="outline"
						size="icon"
						class="text-muted-foreground"
						aria-label="Open in dock"
						title="Open in dock"
						onclick={onOpenInDock}
					>
						<PanelBottomOpen />
					</Button>
				{/if}
			</div>
		</div>
		{#if nothingSelected}
			<div class="flex shrink-0 flex-wrap items-center gap-2 text-xs">
				<p role="status" data-log-nothing-selected class="font-medium">No selected containers on current Pods.</p>
				<Button variant="outline" size="xs" onclick={() => (sourcesOpen = true)}>Review Pods</Button>
			</div>
		{/if}
		{#if notices.problems}<p role="status" data-log-problems class="text-xs text-amber-700 dark:text-amber-400 [overflow-wrap:anywhere]">{notices.problems}</p>{/if}
		{#if notices.notes}<p data-log-notes class="text-xs text-muted-foreground [overflow-wrap:anywhere]">{notices.notes}</p>{/if}
		<!-- A check that finishes at once would only flash the line. -->
		{#if keptLines && (connecting.shown || logStatus !== "connecting")}<p role="status" class="text-xs text-muted-foreground [overflow-wrap:anywhere]">{keptLines}</p>{/if}
		{#if exportNotice}<p role="status" class="text-xs text-muted-foreground">{exportNotice}</p>{/if}
		{#if logError}
			<FriendlyError
				mode="compact"
				error={logError}
				context={{
					operation: "partial",
					fallbackTitle: "Log stream failed",
					partial: true,
				}}
			/>
		{/if}
		<div class="relative flex min-h-24 flex-1 flex-col">
			<div
				bind:this={logViewport}
				data-log-viewport
				class="relative min-h-0 flex-1 overflow-auto rounded-md border bg-background/50 [overflow-anchor:none]"
			>
				{#if lineCount === 0}
					<div class="flex items-center gap-2 p-3 text-sm text-muted-foreground">
						{#if connecting.shown}<Spinner class="size-3.5" />{/if}
						<span>{logPaused ? "Paused. New lines are held until you resume." : logMessage || "Waiting for log lines..."}</span>
					</div>
				{:else if visibleLogLines.length === 0}
					<div class="p-3 text-sm text-muted-foreground">No log lines match the current filters.</div>
				{:else}
					{#if active}{#each visibleLogLines as line (line.index)}
						{@const key = rowKey(line)}
						<LogEntry
							{line}
							layout={logLayout}
							wrap={logWrapLines}
							open={expandAll !== toggledRows.has(key)}
							term={logFilterTerm}
							levelColumn={hasLevels}
							showSource={isAggregate}
							{target}
							reusedPods={reused}
							onToggle={() => toggleRow(key)}
							{formatFullTimestamp}
							{formatLogTime}
						/>
					{/each}{/if}
				{/if}
			</div>
			{#if unseenCount > 0}
				<Button
					class="absolute left-1/2 z-10 -translate-x-1/2 rounded-full px-3 shadow-lg {logLatestFirst
						? 'top-3'
						: 'bottom-3'}"
					onclick={onJumpToLatest}
				>
					{#if logLatestFirst}<ArrowUp data-icon="inline-start" />{:else}<ArrowDown
							data-icon="inline-start"
						/>{/if}
					{unseenCount} new line{unseenCount === 1 ? "" : "s"}
				</Button>
			{/if}
		</div>
	</div>
{/if}
