<script lang="ts">
	import { Copy } from "lucide-svelte";
	import { Button } from "@/components/ui/svelte";
	import type { LogLayout } from "@/lib/settings";
	import type { ResourceSummary } from "@/lib/types";
	import type { ParsedLogLine } from "./log-helpers";
	import { logSourceIdentity, logSourceSuffix } from "./log-sources";
	import { formatLogField, highlightSegments, inlineLogText, type LogLevel } from "./log-structure";

	const LEVEL_LABELS = {
		error: "ERR",
		warn: "WRN",
		info: "INF",
		debug: "DBG",
	} satisfies Record<LogLevel, string>;
	const LEVEL_BADGE_CLASSES = {
		error: "bg-red-600 text-white dark:bg-red-400 dark:text-red-950",
		warn: "bg-amber-500/15 text-amber-700 dark:text-amber-400",
		info: "text-sky-700 dark:text-sky-300",
		debug: "text-muted-foreground",
	} satisfies Record<LogLevel, string>;

	let {
		line,
		layout,
		wrap,
		open,
		term,
		levelColumn,
		showSource,
		target,
		reusedPods,
		onToggle,
		formatFullTimestamp,
		formatLogTime,
	}: {
		line: ParsedLogLine;
		layout: LogLayout;
		wrap: boolean;
		open: boolean;
		term: string;
		levelColumn: boolean;
		showSource: boolean;
		target: ResourceSummary;
		reusedPods: Set<string>;
		onToggle: () => void;
		formatFullTimestamp: (timestamp: string | null | undefined) => string;
		formatLogTime: (timestamp: string | undefined) => string;
	} = $props();

	let copied = $state(false);

	const structure = $derived(line.structure);
	const level = $derived(structure.level);
	const sourceSuffix = $derived(line.source ? logSourceSuffix(line.source, reusedPods) : "");
	const sourceLabel = $derived(showSource && line.source ? line.source.podName + sourceSuffix : "");
	// The UID or restart needs more room beside the container than a plain name does.
	const sourceWidth = $derived(line.source && (line.source.restart || reusedPods.has(line.source.podName)) ? "max-w-[50%]" : "max-w-[30%]");
	const identity = $derived(line.source ? logSourceIdentity(target, line.source) : "");
	const edgeClass = $derived(
		level === "error"
			? "border-l-red-500"
			: level === "warn"
				? "border-l-amber-500"
				: "border-l-transparent",
	);
	const clip = $derived(wrap ? "[overflow-wrap:anywhere]" : "truncate");

	function toggleFromRow() {
		// Keep text selection usable: finishing a drag-select should not collapse the row.
		if (window.getSelection()?.toString()) return;
		onToggle();
	}

	function onRowKeydown(event: KeyboardEvent) {
		if (event.target !== event.currentTarget) return;
		if (event.key !== "Enter" && event.key !== " ") return;
		event.preventDefault();
		onToggle();
	}

	async function copyLine(event: MouseEvent) {
		event.stopPropagation();
		try {
			await navigator.clipboard.writeText(line.raw);
			copied = true;
		} catch {
			// Clipboard access can be missing or denied; leave the button label unchanged.
			copied = false;
		}
	}
</script>

{#snippet highlighted(text: string)}{#each highlightSegments(text, term) as segment, index (index)}{#if segment.match}<mark class="rounded-sm bg-yellow-300/40 text-inherit">{segment.text}</mark>{:else}{segment.text}{/if}{/each}{/snippet}

{#snippet time()}
	<time
		class="min-w-[12ch] shrink-0 whitespace-nowrap font-mono text-[11px] leading-[17px] text-muted-foreground tabular-nums"
		datetime={line.timestamp}
		title={formatFullTimestamp(line.timestamp)}
	>
		{formatLogTime(line.timestamp)}
	</time>
{/snippet}

{#snippet badge()}
	{#if levelColumn}
		<span
			class="mt-[1.5px] inline-flex min-w-[30px] shrink-0 justify-center self-start rounded-[3px] px-1 font-mono text-[9.5px] font-bold leading-[14px] {level
				? LEVEL_BADGE_CLASSES[level]
				: ''}"
		>
			{level ? LEVEL_LABELS[level] : ""}
		</span>
	{/if}
{/snippet}

{#snippet source(extra: string)}
	{#if sourceLabel}
		<span
			data-log-source
			class="overflow-hidden whitespace-nowrap font-mono text-[10.5px] text-muted-foreground {sourceWidth} {extra}"
			title={identity}
		><span class="min-w-[4ch] shrink-[1000] truncate">{line.source?.podName}</span><span data-log-source-suffix class="min-w-0 overflow-hidden text-ellipsis whitespace-pre">{sourceSuffix}</span></span>
	{/if}
{/snippet}

{#snippet headline(extra: string)}
	<span data-log-headline class="min-w-0 text-[12.5px] font-medium leading-[17px] text-foreground {extra}">
		{@render highlighted(structure.headline)}
	</span>
{/snippet}

{#snippet errorText(extra: string)}
	{#if structure.error}
		<div class="font-mono text-[11.5px] leading-4 text-red-600 dark:text-red-300 {extra}">
			{@render highlighted(structure.error)}
		</div>
	{/if}
{/snippet}

{#snippet fieldChips()}
	{#if structure.fields.length > 0}
		<div class="flex w-full min-w-0 flex-wrap gap-[3px]">
			{#each structure.fields as field, index (index)}
				<span
					class="max-w-full min-w-0 rounded border bg-muted/40 px-1.5 font-mono text-[10.5px] leading-[15px] whitespace-pre-wrap [overflow-wrap:anywhere] text-foreground/85"
				>
					{@render highlighted(formatLogField(field))}
				</span>
			{/each}
		</div>
	{/if}
{/snippet}

{#snippet fieldText(extra: string)}
	{#if structure.fields.length > 0}
		<div class="font-mono text-[11px] leading-4 text-foreground/85 {extra} {!wrap ? 'max-h-4' : ''}">
			{#each structure.fields as field, index (index)}
				<span class="mr-2.5 {wrap ? 'whitespace-pre-wrap' : 'whitespace-pre'}">{@render highlighted(formatLogField(field))}</span>
			{/each}
		</div>
	{/if}
{/snippet}

{#if layout === "stacked"}
	<div
		data-log-row
		class="border-b border-l-2 border-b-border/40 px-2.5 py-1 hover:bg-muted/40 {edgeClass}">
		<div class="flex min-w-0 items-start gap-[7px]">
			{@render time()}
			{@render badge()}
			{@render headline(`flex-1 ${clip}`)}
			{@render source("ml-auto flex shrink-0 leading-[17px]")}
		</div>
		{@render errorText(`mt-px ${clip}`)}
		{#if structure.fields.length > 0}
			<div class="mt-[3px]">
				{#if wrap}{@render fieldChips()}{:else}{@render fieldText("truncate")}{/if}
			</div>
		{/if}
	</div>
{:else if layout === "gutter"}
	<div
		data-log-row
		class="flex min-w-0 items-start gap-2 border-b border-l-2 border-b-border/30 py-[3px] pl-2.5 pr-2.5 hover:bg-muted/40 {edgeClass}"
	>
		{@render time()}
		{@render badge()}
		<div class="min-w-0 flex-1">
			<div class="flex min-w-0 items-start gap-2">
				{@render headline(`flex-1 ${clip}`)}
				{@render source("ml-auto flex shrink-0 leading-[17px]")}
			</div>
			{@render errorText(clip)}
			{@render fieldText(clip)}
		</div>
	</div>
{:else}
	<div
		data-log-row
		role="button"
		tabindex="0"
		aria-expanded={open}
		class="flex min-w-0 cursor-pointer items-start gap-[7px] border-l-2 px-2.5 py-0.5 hover:bg-muted/40 {edgeClass} {open
			? 'bg-muted/50'
			: ''}"
		onclick={toggleFromRow}
		onkeydown={onRowKeydown}
	>
		{@render time()}
		{@render badge()}
		<div class="min-w-0 flex-1">
			{#if open}{@render source("flex w-fit leading-[18px]")}{/if}
			<div data-log-summary class="text-[12px] leading-[18px] {open ? '[overflow-wrap:anywhere]' : 'max-h-[18px] truncate'}">
				{#if !open}{@render source("mr-2 inline-flex align-bottom")}{/if}<span data-log-headline
					class="font-medium text-foreground">{@render highlighted(open ? structure.headline : inlineLogText(structure.headline))}</span
				>{#if !open && structure.error}<span
						class="ml-2 font-mono text-red-600 dark:text-red-300"
						>{@render highlighted(inlineLogText(structure.error))}</span
					>{/if}{#if !open && structure.fields.length > 0}<span
						class="ml-2 font-mono text-foreground/75"
						>{#each structure.fields as field, index (index)}<span class="mr-2 whitespace-pre"
								>{@render highlighted(formatLogField(field))}</span
							>{/each}</span
					>{/if}
			</div>
			{#if open}
				<div data-log-details class="flex flex-col items-start gap-1 pb-1 pt-0.5">
					{@render errorText("[overflow-wrap:anywhere]")}
					{@render fieldChips()}
					{#if identity}<div data-log-identity class="font-mono text-[10.5px] leading-[15px] text-muted-foreground [overflow-wrap:anywhere]">{identity}</div>{/if}
					<Button variant="outline" size="xs" onclick={copyLine}>
						<Copy data-icon="inline-start" />
						{copied ? "Copied" : "Copy line"}
					</Button>
				</div>
			{/if}
		</div>
	</div>
{/if}
