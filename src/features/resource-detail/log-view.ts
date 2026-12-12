import type { LogTimeRange } from "@/lib/types";
import type { ParsedLogLine } from "./log-helpers";

function utc(value: string): string | undefined {
	const normalized = value.trim().replace(" ", "T").replace(/Z$/, "");
	if (!/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}$/.test(normalized)) return;
	const date = new Date(`${normalized}Z`);
	// Reject normalized dates such as February 30 and times such as 24:00.
	if (Number.isFinite(date.getTime()) && date.toISOString().slice(0, 19) === normalized) {
		return `${normalized}Z`;
	}
}

export function parseLogRange(from: string, until: string): LogTimeRange | undefined {
	const start = utc(from);
	const end = utc(until);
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
