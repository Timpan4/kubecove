import { formatExactTimestamp } from "@/components/timestamp-format";
import type { TimestampTimezone } from "@/lib/settings";
import type { LogTimeRange } from "@/lib/types";
import type { ParsedLogLine } from "./log-helpers";
import { logSourceLabel } from "./log-sources";

export function logRangeInput(instant: string, zone: TimestampTimezone): string {
	const formatted = formatExactTimestamp(instant, zone, "second")?.replace(/ UTC$/, "");
	const parts = formatted?.match(/^(\d{1,4})(-.*)$/);
	return parts ? parts[1].padStart(4, "0") + parts[2] : "";
}

// Like getTimezoneOffset, but retain historical offsets that include seconds.
function offsetMs(date: Date): number {
	const wall = new Date(0);
	// Date.UTC would map years 0000–0099 into the twentieth century.
	wall.setUTCFullYear(date.getFullYear(), date.getMonth(), date.getDate());
	wall.setUTCHours(date.getHours(), date.getMinutes(), date.getSeconds(), date.getMilliseconds());
	return date.getTime() - wall.getTime();
}

function utc(value: string, zone: TimestampTimezone, applied?: string): string | undefined {
	// A repeated local time loses its offset in the editor. Its unchanged value still has a known instant.
	const text = value.trim().replace("T", " ");
	const wall = zone === "utc" ? text.replace(/Z$/, "") : text;
	if (applied && wall && wall === logRangeInput(applied, zone)) return applied;
	if (!/^\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}$/.test(wall)) return;
	const date = new Date(wall.replace(" ", "T") + (zone === "utc" ? "Z" : ""));
	if (!Number.isFinite(date.getTime())) return;
	const iso = date.toISOString();
	// Round-trip to reject calendar overflow, 24:00 and skipped local times.
	if (iso.length !== 24 || logRangeInput(iso, zone) !== wall) return;
	if (zone === "local") {
		// Date picks one occurrence. Reject a second instant with the same wall time.
		const offset = offsetMs(date);
		for (const delta of [-86_400_000, 86_400_000]) {
			const shift = offsetMs(new Date(date.getTime() + delta)) - offset;
			if (shift && logRangeInput(new Date(date.getTime() + shift).toISOString(), zone) === wall) return;
		}
	}
	return iso.replace(".000Z", "Z");
}

export function parseLogRange(from: string, until: string, zone: TimestampTimezone, applied?: LogTimeRange): LogTimeRange | undefined {
	const start = utc(from, zone, applied?.start);
	const end = utc(until, zone, applied?.end);
	if (start && end && start < end) return { start, end };
}

export function logViewText(lines: ParsedLogLine[], aggregate: boolean, reusedPods = new Set<string>()): string {
	return lines.map(({ raw, source }) => {
		if (!aggregate || !source?.podName) return raw;
		return `[${logSourceLabel(source, reusedPods)}] ${raw}`;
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
