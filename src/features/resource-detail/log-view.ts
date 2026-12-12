import { formatExactTimestamp } from "@/components/timestamp-format";
import type { TimestampTimezone } from "@/lib/settings";
import type { LogTimeRange } from "@/lib/types";
import type { ParsedLogLine } from "./log-helpers";

export function logRangeInput(instant: string, zone: TimestampTimezone): string {
	return formatExactTimestamp(instant, zone, "second")?.replace(/ UTC$/, "").padStart(19, "0") ?? "";
}

function utc(value: string, zone: TimestampTimezone): string | undefined {
	const text = value.trim().replace("T", " ");
	const wall = zone === "utc" ? text.replace(/Z$/, "") : text;
	if (!/^\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}$/.test(wall)) return;
	const date = new Date(wall.replace(" ", "T") + (zone === "utc" ? "Z" : ""));
	if (!Number.isFinite(date.getTime())) return;
	const iso = date.toISOString();
	// Round-trip to reject calendar overflow, 24:00 and skipped local times.
	if (iso.length !== 24 || logRangeInput(iso, zone) !== wall) return;
	if (zone === "local") {
		// Date silently picks one occurrence of a repeated hour. Check the offsets
		// on either side of the transition, including half-hour clock changes.
		for (const delta of [-86_400_000, 86_400_000]) {
			const offset = new Date(date.getTime() + delta).getTimezoneOffset();
			const shift = offset - date.getTimezoneOffset();
			if (shift && logRangeInput(new Date(date.getTime() + shift * 60_000).toISOString(), zone) === wall) return;
		}
	}
	return iso.replace(".000Z", "Z");
}

export function parseLogRange(from: string, until: string, zone: TimestampTimezone): LogTimeRange | undefined {
	const start = utc(from, zone);
	const end = utc(until, zone);
	if (start && end && start < end) return { start, end };
}

export function logViewText(lines: ParsedLogLine[], aggregate: boolean): string {
	return lines.map(({ raw, source }) => {
		if (!aggregate || !source?.podName) return raw;
		const container = source.container ? `/${source.container}` : "";
		return `[${source.podName}${container}] ${raw}`;
	}).join("\n");
}

export function downloadLogView(text: string): void {
	const url = URL.createObjectURL(new Blob([text], { type: "text/plain;charset=utf-8" }));
	try {
		const link = document.createElement("a");
		link.href = url;
		link.download = "kubecove-logs.txt";
		link.click();
	} finally {
		setTimeout(() => URL.revokeObjectURL(url), 0);
	}
}
