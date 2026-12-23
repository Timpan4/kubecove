import type { LogLineSource } from "@/lib/types";
import { MAX_RETAINED_LOG_LINES, type ParsedLogLine, parseLogLine } from "./log-helpers";

/** A line of an aggregate stream with its place in time. */
export interface OrderedLogEntry {
	line: string;
	source?: LogLineSource;
	order: string;
}

const STAMP_RE = /^(\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2})(?:\.(\d+))?(Z|[+-]\d{2}:\d{2})\s/;

/** A key that sorts Kubernetes timestamps, which drop trailing zeros and may carry an offset. */
export function logOrderKey(line: string): string | undefined {
	const match = line.match(STAMP_RE);
	if (!match) return undefined;
	let second = match[1];
	if (match[3] !== "Z") {
		const time = Date.parse(match[1] + match[3]);
		if (Number.isNaN(time)) return undefined;
		second = new Date(time).toISOString().slice(0, 19);
	}
	return `${second}.${(match[2] ?? "").slice(0, 9).padEnd(9, "0")}`;
}

/** The newest entries by time. Entries of the same instant keep their arrival order. */
export function newestLogEntries<Entry extends { order?: string }>(entries: Entry[], limit = MAX_RETAINED_LOG_LINES): Entry[] {
	let sorted = true;
	for (let index = 1; sorted && index < entries.length; index += 1) {
		sorted = (entries[index - 1].order ?? "") <= (entries[index].order ?? "");
	}
	const ordered = sorted ? entries : entries.toSorted((a, b) => {
		const [left, right] = [a.order ?? "", b.order ?? ""];
		return left < right ? -1 : left > right ? 1 : 0;
	});
	return ordered.length > limit ? ordered.slice(-limit) : ordered;
}

/** Merges a batch by time. `startIndex` numbers the batch in arrival order. */
export function mergeLogBatch(lines: ParsedLogLine[], entries: OrderedLogEntry[], startIndex: number): ParsedLogLine[] {
	const parsed = entries.map((entry, index) => ({ ...parseLogLine(entry, startIndex + index), order: entry.order }));
	return newestLogEntries([...lines, ...parsed]);
}
