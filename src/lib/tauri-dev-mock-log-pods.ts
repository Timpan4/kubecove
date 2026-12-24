import data from "./log-pods-workspace.json";
import type { AggregatedLogStreamRequest, LogSourceSelection, LogSourceState, LogSourceStatus, StreamMessage } from "./types";

/**
 * A StatefulSet stream the "logs-pods" script drives: a rollout, a denied and a waiting
 * container, a reconnect and the limits. `rust/gpui/tests/common/log_pods.rs` mirrors it for GPUI.
 */
type MockSource = Omit<LogSourceState, "status"> & { status: string; lines: string[] };
type PodStream = { sources: MockSource[]; selection: LogSourceSelection; send: (message: StreamMessage) => void };

const streams = new Map<string, PodStream>();

function read(stream: PodStream, source: MockSource): boolean {
	const { pods, excludedContainers } = stream.selection;
	const pod = source.podUid ?? "";
	return !excludedContainers.includes(source.container) && (pods.mode === "follow" ? !pods.excluded.includes(pod) : pods.uids.includes(pod));
}

function report(id: string, stream: PodStream): void {
	const sources = stream.sources.map(({ lines: _lines, ...source }): LogSourceState => {
		const pinnedOut = stream.selection.pods.mode === "pinned" && !stream.selection.pods.uids.includes(source.podUid ?? "");
		// SAFETY: the fixture holds only statuses of the contract.
		const own = source.status as LogSourceStatus;
		if (own === "left" || read(stream, { ...source, lines: [] })) return { ...source, status: own };
		return { ...source, message: undefined, status: pinnedOut ? "notFollowed" : "excluded" };
	});
	stream.send({ type: "logSources", streamId: id, sources, unlisted: 0, limit: data.limit });
}

function lines(id: string, stream: PodStream, source: MockSource, batch = source.lines): void {
	if (batch.length === 0 || source.status !== "streaming" || !read(stream, source)) return;
	const { podName, podUid, container, restart } = source;
	stream.send({ type: "logLines", streamId: id, lines: batch, source: { podName, podUid, container, restart } });
}

export function startLogPods(id: string, request: Pick<AggregatedLogStreamRequest, "selection">, send: (message: StreamMessage) => void): void {
	const stream: PodStream = { sources: data.sources.map((source) => ({ ...source })), selection: request.selection ?? { pods: { mode: "follow", excluded: [] }, excludedContainers: [] }, send };
	streams.set(id, stream);
	send({ type: "started", streamId: id, label: "logs" });
	send({ type: "status", streamId: id, status: "connected", message: "Streaming 4 pod containers" });
	report(id, stream);
	for (const source of stream.sources) lines(id, stream, source);
}

export function selectLogPods(id: string, selection: LogSourceSelection): boolean {
	const stream = streams.get(id);
	if (!stream) return false;
	const before = new Set(stream.sources.filter((source) => read(stream, source)));
	stream.selection = selection;
	report(id, stream);
	// A source that comes back replays its tail. The others keep their stream.
	for (const source of stream.sources) if (!before.has(source)) lines(id, stream, source);
	return true;
}

export function stopLogPods(id: string): void {
	streams.delete(id);
}

export function openLogPods(): number {
	return streams.size;
}

export function logPodsEvent(event: "roll" | "rollout" | "reconnect" | "sidecar" | "crowd" | "flood"): void {
	if (streams.size === 0) throw new Error("No controlled Pod log stream");
	for (const [id, stream] of streams) {
		const steady = stream.sources.find((source) => source.podName === "ledger-1");
		if (!steady) throw new Error("The fixture lost its steady Pod");
		if (event === "rollout") {
			const replaced = new Set(data.rollout.map((source) => source.podName));
			stream.sources = stream.sources.map((source) => replaced.has(source.podName) ? { ...source, status: "left", message: undefined } : source);
			stream.sources.push(...data.rollout.map((source) => ({ ...source })));
			report(id, stream);
			for (const source of stream.sources.slice(-data.rollout.length)) lines(id, stream, source);
			continue;
		}
		if (event === "reconnect") {
			const source = stream.sources.at(-1) ?? steady;
			Object.assign(source, data.reconnect);
			report(id, stream);
			lines(id, stream, source, [data.reconnected]);
			continue;
		}
		if (event === "roll") {
			const old = data.sources[0].podUid;
			stream.sources = stream.sources.map((source) => source.podUid === old ? { ...source, status: "left", message: undefined } : source);
			stream.sources.push({ ...data.replacement });
		} else if (event === "sidecar") stream.sources.push({ ...data.sidecar });
		else if (event === "crowd") stream.sources.push({ ...data.crowded });
		if (event !== "flood") report(id, stream);
		if (event === "roll" || event === "sidecar") lines(id, stream, stream.sources.at(-1) ?? steady);
		if (event === "roll" || event === "flood") lines(id, stream, steady, Array.from({ length: event === "flood" ? data.flood : 1 }, () => data.steady));
	}
}
