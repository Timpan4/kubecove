import type { Scenario } from "./contract";

// Lord Howe skips and repeats 30 minutes today and repeated 36m20s in 1895.
export const LOG_TIME_ZONE = "Australia/Lord_Howe";

export function usesLocalLogTime(scenario: Scenario): boolean {
	return scenario.steps.some((step) => step.action === "setLogTimezone" || step.action === "fillLocalLogTime" || (step.action === "expectLogTimestampTooltip" && step.local));
}

// Compute expectations independently of both the browser and the runner's local zone.
export function localClock(utc: string): string {
	const formatter = new Intl.DateTimeFormat("en-GB", {
		timeZone: LOG_TIME_ZONE,
		year: "numeric", month: "2-digit", day: "2-digit",
		hourCycle: "h23", hour: "2-digit", minute: "2-digit", second: "2-digit", fractionalSecondDigits: 3,
	});
	const parts = Object.fromEntries(formatter.formatToParts(new Date(utc)).map(({ type, value }) => [type, value]));
	return `${parts.year}-${parts.month}-${parts.day} ${parts.hour}:${parts.minute}:${parts.second}.${parts.fractionalSecond}`;
}
