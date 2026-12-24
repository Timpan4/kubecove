<script lang="ts">
	import { untrack } from "svelte";
	import { formatExactTimeOnly, formatExactTimestamp } from "@/components/timestamp-format";
	import { settingsStore } from "@/lib/settings-store";
	import LogsTab from "./LogsTab.svelte";
	import { filterOrderedParsedLogLines, orderParsedLogLines } from "./log-helpers";
	import type { LogLevel } from "./log-structure";
	import type { LogSession } from "./logSession.svelte";

	interface ScrollAnchor {
		row: HTMLElement;
		top: number;
	}

	let {
		session,
		active,
		onOpenInDock,
	}: {
		session: LogSession;
		active: boolean;
		onOpenInDock?: () => void;
	} = $props();

	let logViewport = $state<HTMLElement | null>(null);
	let seenAppendedCount = 0;
	let pinnedToLatest = $state(true);
	let programmaticScrollTop: number | null = null;
	let savedScrollTop = 0;
	let unseenCount = $state(0);
	const timezone = $derived($settingsStore.timestampTimezone);
	const logLayout = $derived($settingsStore.logLayout);
	const orderedVisibleLogLines = $derived(orderParsedLogLines(session.lines, session.latestFirst));
	const logFilterTerm = $derived(session.filter.trim().toLowerCase());
	const textMatchedLogLines = $derived(
		filterOrderedParsedLogLines(orderedVisibleLogLines, logFilterTerm),
	);
	// Unleveled lines stay visible: level chips only filter lines whose level was detected.
	const visibleLogLines = $derived(
		session.hiddenLevels.size === 0
			? textMatchedLogLines
			: textMatchedLogLines.filter((line) => {
					const level = line.structure.level;
					return !level || !session.hiddenLevels.has(level);
				}),
	);
	const levelCounts = $derived.by(() => {
		const counts = { error: 0, warn: 0, info: 0, debug: 0 } satisfies Record<LogLevel, number>;
		for (const line of session.lines) {
			const level = line.structure.level;
			if (level) counts[level] += 1;
		}
		return counts;
	});

	function formatLogTime(timestamp: string | undefined): string {
		return formatExactTimeOnly(timestamp, timezone) ?? "-";
	}

	function formatFullTimestamp(timestamp: string | null | undefined): string {
		return formatExactTimestamp(timestamp, timezone, "millisecond") ?? timestamp ?? "-";
	}

	$effect.pre(() => {
		void session.resetCount;
		seenAppendedCount = 0;
		unseenCount = 0;
		pinnedToLatest = true;
	});

	function isAtLatest(viewport: HTMLElement): boolean {
		// MDN's scrolled-to-end check; the 1px tolerance absorbs fractional scroll offsets.
		return session.latestFirst
			? viewport.scrollTop <= 1
			: Math.abs(viewport.scrollHeight - viewport.clientHeight - viewport.scrollTop) <= 1;
	}

	function scrollToLatest(viewport: HTMLElement) {
		viewport.scrollTop = session.latestFirst ? 0 : viewport.scrollHeight;
		programmaticScrollTop = viewport.scrollTop;
	}

	function jumpToLatest() {
		pinnedToLatest = true;
		unseenCount = 0;
		if (logViewport) scrollToLatest(logViewport);
	}

	$effect.pre(() => {
		if (!active) savedScrollTop = untrack(() => logViewport?.scrollTop ?? savedScrollTop);
	});
	$effect(() => {
		if (!active) return;
		const viewport = untrack(() => logViewport);
		if (viewport && !untrack(() => pinnedToLatest)) {
			viewport.scrollTop = savedScrollTop;
			programmaticScrollTop = viewport.scrollTop;
		}
	});

	// Every visible row is a candidate so the anchor survives eviction of the top row.
	function findScrollAnchors(viewport: HTMLElement): ScrollAnchor[] {
		const anchors: ScrollAnchor[] = [];
		const bottom = viewport.scrollTop + viewport.clientHeight;
		for (const row of viewport.querySelectorAll<HTMLElement>("[data-log-row]")) {
			if (row.offsetTop >= bottom) break;
			if (row.offsetTop + row.offsetHeight > viewport.scrollTop) anchors.push({ row, top: row.offsetTop });
		}
		return anchors;
	}

	$effect(() => {
		const viewport = logViewport;
		if (!viewport) return;
		const onScroll = () => {
			if (!active) return;
			// Our own follow scroll reports late; lines appended meanwhile must not read as scrolling away.
			if (viewport.scrollTop === programmaticScrollTop) return;
			pinnedToLatest = isAtLatest(viewport);
			// A larger viewport can clamp the browser's scroll position at the tail.
			programmaticScrollTop = pinnedToLatest ? viewport.scrollTop : null;
			if (pinnedToLatest) unseenCount = 0;
		};
		viewport.addEventListener("scroll", onScroll, { passive: true });
		// Resizing a pinned viewport changes the last scroll position even
		// when no lines arrived. Leave readers who scrolled back in place.
		const resize = new ResizeObserver(() => {
			if (active && pinnedToLatest && viewport.scrollTop === programmaticScrollTop) scrollToLatest(viewport);
		});
		resize.observe(viewport);
		return () => {
			resize.disconnect();
			viewport.removeEventListener("scroll", onScroll);
		};
	});

	$effect(() => {
		void session.latestFirst;
		untrack(jumpToLatest);
	});

	$effect(() => {
		const count = session.appendedCount;
		const added = count - seenAppendedCount;
		seenAppendedCount = count;
		if (added > 0 && !untrack(() => pinnedToLatest)) {
			unseenCount = untrack(() => unseenCount) + added;
		}
	});

	// The viewport disables native overflow-anchor (WebKit lacks it), so keep the row the
	// user is reading in place when lines are prepended or evicted while scrolled away.
	let scrollAnchors: ScrollAnchor[] = [];
	$effect.pre(() => {
		void session.appendedCount;
		const viewport = untrack(() => logViewport);
		scrollAnchors =
			viewport && !untrack(() => pinnedToLatest) ? findScrollAnchors(viewport) : [];
	});

	$effect(() => {
		void session.appendedCount;
		const anchor = scrollAnchors.find((candidate) => candidate.row.isConnected);
		scrollAnchors = [];
		const viewport = untrack(() => logViewport);
		if (!anchor || !viewport) return;
		viewport.scrollTop += anchor.row.offsetTop - anchor.top;
	});

	$effect(() => {
		// visibleLogLines can be the same mutated array, so track the append counter and length.
		void session.appendedCount;
		void visibleLogLines.length;
		void logLayout;
		void session.wrapLines;
		const viewport = logViewport;
		if (!active || !viewport || !pinnedToLatest) return;
		scrollToLatest(viewport);
	});
</script>

<LogsTab
	{active}
	isPod={session.isPod}
	isAggregate={session.isAggregate}
	containerOptions={session.source.containerOptions}
	bind:selectedContainer={session.container}
	logStatus={session.status}
	logMessage={session.message}
	logError={session.error}
	stateLabel={session.stateLabel}
	nothingSelected={session.nothingSelected}
	bind:logFilter={session.filter}
	{logFilterTerm}
	bind:logWrapLines={session.wrapLines}
	bind:logLatestFirst={session.latestFirst}
	{logLayout}
	lineCount={session.lines.length}
	keptLines={session.kept}
	onClear={() => session.clear()}
	bind:logViewport
	bind:logTailLines={session.tailLines}
	bind:logSinceSeconds={session.sinceSeconds}
	bind:previous={session.previous}
	bind:timeRange={session.timeRange}
	onReload={() => session.reconnect()}
	sources={session.sources}
	selection={session.selection}
	dropped={session.dropped}
	pausedDrops={session.pausedDrops}
	target={session.source.resource}
	onSelectSources={(selection) => session.select(selection)}
	logPaused={session.paused}
	pendingCount={session.pendingCount}
	onTogglePause={() => session.togglePause()}
	{unseenCount}
	onJumpToLatest={jumpToLatest}
	hiddenLevels={session.hiddenLevels}
	{levelCounts}
	{visibleLogLines}
	{formatFullTimestamp}
	{formatLogTime}
	{onOpenInDock}
/>
