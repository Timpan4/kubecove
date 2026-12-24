import type { LogTimeRange } from "@/lib/types";

const MARGIN_SECONDS = 60;

/**
 * The time that evidence covers with a minute on either side, in whole seconds like the
 * range fields of the log view. Undefined when nothing has a time.
 */
export function evidenceWindow(timestamps: readonly (string | undefined)[]): LogTimeRange | undefined {
	const seconds = timestamps.flatMap((value) => {
		const time = Date.parse(value ?? "");
		return Number.isNaN(time) ? [] : [time / 1000];
	});
	if (seconds.length === 0) return undefined;
	const instant = (value: number) => new Date(value * 1000).toISOString().replace(".000Z", "Z");
	return {
		start: instant(Math.floor(Math.min(...seconds)) - MARGIN_SECONDS),
		end: instant(Math.ceil(Math.max(...seconds)) + MARGIN_SECONDS),
	};
}
