import { SvelteSet } from "svelte/reactivity";
import { untrack } from "svelte";
import {
	closeStreamChannel,
	createStreamChannel,
	selectLogSources,
	startAggregatedLogStream,
	startPodLogStream,
	stopStream,
	type TauriClient,
} from "@/lib/tauri";
import type {
	AggregatedLogStreamRequest,
	LogLineSource,
	LogSourceSelection,
	LogSourcesMessage,
	LogTimeRange,
	PodLogStreamRequest,
	ResourceSummary,
	StreamMessage,
} from "@/lib/types";
import { appendParsedLogBatch, type LogStreamStatus, MAX_RETAINED_LOG_LINES, type ParsedLogLine } from "./log-helpers";
import { logOrderKey, mergeLogBatch, newestLogEntries, type OrderedLogEntry } from "./log-order";
import { FOLLOW_ALL, logSourceIncluded, selectsNoLogSource } from "./log-sources";
import type { LogLevel } from "./log-structure";

type LogStreamRequest =
	| { mode: "pod"; request: PodLogStreamRequest }
	| { mode: "aggregate"; request: AggregatedLogStreamRequest }
	| null;

export interface LogSource {
	client: TauriClient;
	resource: ResourceSummary;
	/** The listed Pod's UID, when the details read supplied it. */
	podUid?: string;
	kubeconfigSourceKey?: string;
	containerOptions: string[];
}

export interface LogViewOptions {
	container: string;
	filter: string;
	wrapLines: boolean;
	latestFirst: boolean;
	/** Opens on the container's previous run. */
	previous?: boolean;
	/** Opens on this period instead of the live log. */
	timeRange?: LogTimeRange;
}

/** Resolves to the reason the stream must not start, or null when it may. */
type StartCheck = () => Promise<string | null>;

/**
 * One log stream with its options and retained lines. It lives in its own effect root, so
 * the detail panel can hand the running stream to the session dock without restarting it.
 * Its owner must call `dispose`.
 */
export class LogSession {
	container = $state("");
	filter = $state("");
	wrapLines = $state(true);
	latestFirst = $state(false);
	tailLines = $state(200);
	sinceSeconds = $state<number | undefined>(undefined);
	previous = $state(false);
	timeRange = $state<LogTimeRange>();
	readonly hiddenLevels = new SvelteSet<LogLevel>();

	/** What an aggregate stream reads. Change it with `select`. */
	selection = $state.raw<LogSourceSelection>(FOLLOW_ALL);
	/** The state of every source, once the backend reported it. */
	sources = $state.raw<LogSourcesMessage | null>(null);

	status = $state<LogStreamStatus>("idle");
	message = $state("Log stream idle");
	error = $state<unknown>(null);
	lines = $state.raw<ParsedLogLine[]>([]);
	paused = $state(false);
	pendingCount = $state(0);
	/** Lines added since the last reset, evicted ones included. */
	appendedCount = $state(0);
	/** Older lines were dropped to stay within the retained limit. */
	dropped = $state(false);
	/** Lines of the current or last pause that no longer fit and never showed. */
	pausedDrops = $state(0);
	/** Bumped when the lines restart, so a view returns to the latest line. */
	resetCount = $state(0);
	/** Names what the lines were read from while they are older than the selected options. */
	kept = $state("");
	/** The Pod the current stream reads. Set when it starts, then kept once docked. */
	startedUid: string | undefined;

	#read = $state.raw<() => LogSource>(() => {
		throw new Error("Log session has no source");
	});
	#startCheck: StartCheck | null = null;
	#reconnectVersion = $state(0);
	#nextLineIndex = 0;
	#pending: OrderedLogEntry[] = [];
	#incoming: OrderedLogEntry[] = [];
	/** Places a line without a timestamp after the newest one that arrived. */
	#lastOrder = "";
	#streamId: string | null = null;
	/** Selections made since the stream started, which its request does not carry. */
	#unsent: LogSourceSelection[] = [];
	#sending: string | null = null;
	#incomingCount = 0;
	#flushFrame: number | null = null;
	#stopEffects = () => {};
	#origin = "";

	readonly source = $derived.by(() => this.#read());
	readonly isPod = $derived(this.source.resource.kind === "Pod" && Boolean(this.source.resource.namespace));
	readonly #aggregateKind = $derived.by(() => {
		const { kind } = this.source.resource;
		return kind === "Deployment" || kind === "StatefulSet" || kind === "Service" ? kind : null;
	});
	readonly isAggregate = $derived(this.#aggregateKind !== null && Boolean(this.source.resource.namespace));
	readonly snapshot = $derived((this.isPod && this.previous) || Boolean(this.timeRange));
	readonly ended = $derived(this.status === "error" || this.status === "stopped");
	/** The live stream runs, but its selection rules out every current Pod. */
	readonly nothingSelected = $derived(
		this.status === "connected" && !this.snapshot && selectsNoLogSource(this.sources, this.selection),
	);
	readonly stateLabel = $derived.by(() => {
		if (this.nothingSelected) return "Not reading";
		if (this.snapshot && this.status === "stopped") return "Snapshot";
		if (this.status === "connected") return this.snapshot ? "Reading" : "Live";
		return this.status.charAt(0).toUpperCase() + this.status.slice(1);
	});
	readonly #request = $derived.by((): LogStreamRequest => {
		const { resource, kubeconfigSourceKey, containerOptions } = this.source;
		const shared = {
			clusterContext: resource.cluster,
			kubeconfigEnvVar: kubeconfigSourceKey,
			namespace: resource.namespace ?? "",
			tailLines: Math.max(0, Math.floor(Number.isFinite(this.tailLines) ? this.tailLines : 0)),
			sinceSeconds: this.sinceSeconds,
			timeRange: this.timeRange,
		};
		if (this.isPod && this.container && containerOptions.includes(this.container)) {
			return {
				mode: "pod",
				request: { ...shared, podName: resource.name, container: this.container, previous: this.previous || undefined },
			};
		}
		if (this.isAggregate && this.#aggregateKind) {
			return { mode: "aggregate", request: { ...shared, targetKind: this.#aggregateKind, targetName: resource.name } };
		}
		return null;
	});
	// A live stream takes a new selection while it runs. A finite read starts over.
	readonly #signature = $derived(
		this.#request ? JSON.stringify([this.#request, this.snapshot ? this.selection : null]) : "",
	);
	readonly #client = $derived(this.source.client);

	private constructor(read: () => LogSource, options: LogViewOptions) {
		this.#read = read;
		this.container = options.container;
		this.filter = options.filter;
		this.wrapLines = options.wrapLines;
		this.latestFirst = options.latestFirst;
		this.previous = options.previous ?? false;
		if (options.timeRange) this.showRange(options.timeRange);
		$effect(() => {
			const options = this.source.containerOptions;
			if (!this.isPod) this.container = "";
			else if (options.length > 0 && !options.includes(this.container)) this.container = options[0];
		});
		// Keep healthy streams alive across tab switches. Restart only on `reconnect`
		// or when the requested target or options change.
		$effect(() => {
			void this.#reconnectVersion;
			void this.#signature;
			const client = this.#client;
			return untrack(() => this.#run(client));
		});
	}

	static open(read: () => LogSource, options: LogViewOptions): LogSession {
		let session: LogSession | undefined;
		// The root also owns the session's deriveds, so they outlive the opening component.
		const stop = $effect.root(() => {
			session = new LogSession(read, options);
		});
		if (!session) throw new Error("Log session did not open");
		session.#stopEffects = stop;
		return session;
	}

	/**
	 * Detaches the session from the panel's reactive target. Every later start asks `check`.
	 * Retained lines stay until it passes, so a refused start loses nothing.
	 */
	pin(check: StartCheck) {
		const source = untrack(() => this.source);
		this.#startCheck = check;
		this.#read = () => source;
	}

	dispose() {
		this.#stopEffects();
		if (this.#flushFrame !== null) cancelAnimationFrame(this.#flushFrame);
		this.#flushFrame = null;
	}

	reconnect() {
		this.#reconnectVersion += 1;
	}

	/** Reads the period that the timeline or an incident covers, with as many lines as fit. */
	showRange(range: LogTimeRange) {
		this.timeRange = range;
		this.sinceSeconds = undefined;
		this.previous = false;
		this.tailLines = MAX_RETAINED_LOG_LINES;
	}

	/** Reads other Pods or containers. Sources that stay keep their stream and lines. */
	select(next: LogSourceSelection) {
		const previous = this.selection;
		this.selection = next;
		if (this.snapshot) return;
		const keep = ({ source }: { source?: LogLineSource }) =>
			!logSourceIncluded(previous, source) || logSourceIncluded(next, source);
		this.#flushQueued();
		this.#pending = this.#pending.filter(keep);
		this.pendingCount = this.#pending.length;
		this.lines = this.lines.filter(keep);
		this.#unsent.push(next);
		void this.#sendSelections();
	}

	/** Sends every step in order, so a source left out and taken back replays its lines. */
	async #sendSelections() {
		const streamId = this.#streamId;
		if (!streamId || this.#sending === streamId) return;
		this.#sending = streamId;
		while (this.#streamId === streamId) {
			const next = this.#unsent.shift();
			if (!next) break;
			const applied = await selectLogSources(this.#client, streamId, next).catch(() => false);
			// The stream reads something else than the view says, so start one that matches.
			if (!applied && this.#streamId === streamId) this.reconnect();
		}
		if (this.#sending === streamId) this.#sending = null;
	}

	clear() {
		if (this.#flushFrame !== null) cancelAnimationFrame(this.#flushFrame);
		this.#flushFrame = null;
		this.#incoming = [];
		this.#incomingCount = 0;
		this.#pending = [];
		this.lines = [];
		this.kept = "";
		this.dropped = false;
		this.pausedDrops = 0;
		this.pendingCount = 0;
		this.appendedCount = 0;
		this.resetCount += 1;
	}

	togglePause() {
		this.#flushQueued();
		if (!this.paused) {
			this.paused = true;
			this.pausedDrops = 0;
			return;
		}
		this.paused = false;
		const pending = this.#pending;
		this.#pending = [];
		this.pendingCount = 0;
		this.#append(pending, pending.length);
	}

	#append(entries: OrderedLogEntry[], count: number) {
		if (this.lines.length + count > MAX_RETAINED_LOG_LINES) this.dropped = true;
		const append = this.isAggregate ? mergeLogBatch : appendParsedLogBatch;
		this.lines = append(this.lines, entries, this.#nextLineIndex + count - entries.length);
		this.#nextLineIndex += count;
		this.appendedCount += count;
	}

	#flush = () => {
		this.#flushFrame = null;
		const entries = this.#incoming;
		const count = this.#incomingCount;
		this.#incoming = [];
		this.#incomingCount = 0;
		if (this.paused) {
			const held = this.#pending.length + count;
			this.#pending = newestLogEntries([...this.#pending, ...entries]);
			if (held > this.#pending.length) {
				this.dropped = true;
				this.pausedDrops += held - this.#pending.length;
			}
			this.pendingCount = this.#pending.length;
			return;
		}
		this.#append(entries, count);
	};

	#queue(lines: string[], source?: LogLineSource) {
		// Lines already on their way when their source was left out.
		if (!logSourceIncluded(this.selection, source)) return;
		for (const line of lines) {
			const order = this.isAggregate ? (logOrderKey(line) ?? this.#lastOrder) : "";
			if (order > this.#lastOrder) this.#lastOrder = order;
			this.#incoming.push({ line, source, order });
		}
		this.#incomingCount += lines.length;
		// Frames stop in a hidden window, so the queue has its own bound. Trim in halves to sort rarely.
		if (this.#incoming.length > 2 * MAX_RETAINED_LOG_LINES) this.#incoming = newestLogEntries(this.#incoming);
		this.#flushFrame ??= requestAnimationFrame(this.#flush);
	}

	#flushQueued() {
		if (this.#flushFrame === null) return;
		cancelAnimationFrame(this.#flushFrame);
		this.#flush();
	}

	/** Empties the view for a stream that reads the selected options. */
	#beginLines() {
		this.clear();
		this.#origin = `Lines from the earlier read of container ${this.container}${this.previous ? " (previous instance)" : ""}.`;
	}

	#run(owner: TauriClient) {
		const target = this.#request;
		const check = target?.mode === "pod" ? this.#startCheck : null;
		if (check) {
			if (this.paused) this.togglePause();
			this.#flushQueued();
			this.kept = this.lines.length > 0 ? this.#origin : "";
		} else this.#beginLines();
		this.paused = false;
		this.error = null;
		this.sources = null;
		this.#streamId = null;
		this.#lastOrder = "";
		this.#unsent = [];
		const sent = this.selection;
		const finite = this.snapshot;
		if (!target) {
			this.status = "idle";
			this.message = "Log stream idle";
			return;
		}
		let cancelled = false;
		let closed = false;
		let stopped = false;
		let streamId: string | null = null;
		this.status = "connecting";
		this.message = "Starting log stream";
		const opened = (id: string) => {
			if (streamId) return;
			streamId = id;
			if (target.mode !== "aggregate") return;
			this.#streamId = id;
			void this.#sendSelections();
		};
		const stop = () => {
			if (this.#streamId === streamId) this.#streamId = null;
			if (streamId && !stopped) {
				stopped = true;
				// The client traces failures. Cleanup must preserve the session's terminal state.
				void stopStream(owner, streamId).catch(() => undefined);
			}
			if (!closed) {
				closed = true;
				closeStreamChannel(channel);
			}
		};
		const channel = createStreamChannel((event: StreamMessage) => {
			if (cancelled || closed) return;
			if (event.type === "started") {
				opened(event.streamId);
				return;
			}
			if (event.type === "logSources") {
				this.sources = event;
				return;
			}
			if (event.type === "status") {
				this.status = event.status;
				this.message = event.message;
				return;
			}
			if (event.type === "logLines" || event.type === "logLine") {
				this.status = "connected";
				this.message = target.mode === "aggregate" ? "Aggregated logs connected" : "Log stream connected";
				this.#queue(event.type === "logLine" ? [event.line] : event.lines, event.source);
				return;
			}
			if (finite && (event.type === "error" || event.type === "stopped")) this.#flushQueued();
			if (event.type === "error") {
				this.status = "error";
				this.message = "Log stream error";
				this.error = event.message;
				stop();
				return;
			}
			if (event.type === "stopped") {
				this.status = "stopped";
				this.message = finite ? "No log lines in this snapshot." : "Log stream stopped";
				stop();
			}
		}, owner);
		const start = () =>
			target.mode === "aggregate"
				? startAggregatedLogStream(owner, { ...target.request, selection: sent }, channel)
				: startPodLogStream(owner, { ...target.request, podUid: this.startedUid }, channel);
		if (!check) this.startedUid = this.source.podUid;
		const started = check
			? check().then((refusal) => {
					if (cancelled) return null;
					if (refusal !== null) throw new Error(refusal);
					this.#beginLines();
					return start();
				})
			: start();
		void started
			.then((id) => {
				if (id === null) return;
				if (cancelled || closed) {
					streamId = id;
					stop();
				} else opened(id);
			})
			.catch((cause: unknown) => {
				if (cancelled || closed) return;
				if (finite) this.#flushQueued();
				this.status = "error";
				this.message = "Log stream failed";
				this.error = cause;
				stop();
			});
		return () => {
			cancelled = true;
			stop();
		};
	}
}
