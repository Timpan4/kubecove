<script lang="ts">
	import { useQueryClient } from "@tanstack/svelte-query";
	import { PanelBottomOpen, Plus } from "lucide-svelte";
	import { onDestroy, untrack } from "svelte";
	import {
		Button,
		Empty,
		EmptyContent,
		EmptyDescription,
		EmptyHeader,
		EmptyTitle,
		TabsContent,
	} from "@/components/ui/svelte";
	import { sessionDock } from "@/features/session-dock/dock.svelte";
	import type { TauriClient } from "@/lib/tauri";
	import type { LogTimeRange, ResourceSummary } from "@/lib/types";
	import type { ParsedLogLine } from "./log-helpers";
	import { LogSession } from "./logSession.svelte";
	import LogSessionView from "./LogSessionView.svelte";

	let {
		client,
		resource,
		podUid,
		kubeconfigSourceKey,
		containerOptions,
		previousRun,
		timeRange,
		selectedContainer = $bindable(""),
		active,
		logFilter = $bindable(""),
		logWrapLines = $bindable(true),
		logLatestFirst = $bindable(false),
		parsedLogLines = $bindable<ParsedLogLine[]>([]),
	}: {
		client: TauriClient;
		resource: ResourceSummary;
		podUid?: string;
		kubeconfigSourceKey?: string;
		containerOptions: string[];
		/** Which run of the container was asked for: its previous one, its current one or either. */
		previousRun?: boolean;
		/** The period that the timeline, an incident or a request path finding asked for. */
		timeRange?: LogTimeRange;
		selectedContainer: string;
		active: boolean;
		logFilter: string;
		logWrapLines: boolean;
		logLatestFirst: boolean;
		parsedLogLines: ParsedLogLine[];
	} = $props();

	const queryClient = useQueryClient();
	const docked = $derived(sessionDock.logsFor(resource, podUid));

	/** A run that was asked for opens again with its own container, whichever one a docked stream shows now. */
	function open(): LogSession {
		return LogSession.open(() => ({ client, resource, podUid, kubeconfigSourceKey, containerOptions }), {
			container: asked.previous === undefined ? selectedContainer : asked.container,
			filter: logFilter,
			wrapLines: logWrapLines,
			latestFirst: logLatestFirst,
			previous: asked.previous,
			timeRange,
		});
	}

	// A stream has one owner: this pane, or the dock once it is handed over.
	// The dock's stream answers for this target unless another container's logs, another run's or another period's were asked for.
	// `selectedContainer` follows the shown stream, so what was asked for is kept from the start.
	const asked = untrack(() => ({ container: selectedContainer, previous: previousRun }));
	const answer = $derived(docked.findLast(({ session }) => (!asked.container || session.container === asked.container) &&
		(asked.previous === undefined || session.previous === asked.previous) &&
		(!timeRange || (session.timeRange?.start === timeRange.start && session.timeRange.end === timeRange.end))));
	const shown = $derived(answer ?? docked.at(-1));
	let own = $state.raw(untrack(() => (answer ? null : open())));
	onDestroy(() => own?.dispose());

	$effect(() => {
		if (own === null && docked.length === 0) own = untrack(open);
	});

	$effect(() => {
		const range = timeRange;
		if (!range) return;
		untrack(() => {
			// A docked stream keeps what its user chose, so the period gets its own stream.
			if (own) own.showRange(range);
			else if (!answer) own = open();
		});
	});

	$effect(() => {
		const session = own ?? shown?.session;
		if (!session) return;
		selectedContainer = session.container;
		logFilter = session.filter;
		logWrapLines = session.wrapLines;
		logLatestFirst = session.latestFirst;
		parsedLogLines = session.lines;
	});

	$effect(() => {
		if (!active) return;
		untrack(() => {
			if (own && (own.status === "error" || (own.status === "stopped" && !own.snapshot))) own.reconnect();
		});
	});

	function openInDock() {
		if (!own) return;
		const session = own;
		own = null;
		sessionDock.adoptLogs(session, queryClient);
	}
</script>

<TabsContent value="logs" class="flex min-h-0 flex-col">
	{#if own}
		<LogSessionView session={own} {active} onOpenInDock={openInDock} />
	{:else if shown}
		<Empty class="min-h-72 flex-1 border border-dashed">
			<EmptyHeader>
				<EmptyTitle>{docked.length} log {docked.length === 1 ? "stream" : "streams"} in the dock</EmptyTitle>
				<EmptyDescription>A docked stream keeps running until you close it or leave this workspace.</EmptyDescription>
			</EmptyHeader>
			<EmptyContent class="flex-row flex-wrap justify-center">
				<Button variant="outline" onclick={() => sessionDock.show(shown.key)}>
					<PanelBottomOpen data-icon="inline-start" /> Show in dock
				</Button>
				<Button variant="outline" onclick={() => (own = open())}>
					<Plus data-icon="inline-start" /> Open another stream
				</Button>
			</EmptyContent>
		</Empty>
	{/if}
</TabsContent>
