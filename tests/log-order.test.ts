import { describe, expect, test } from "bun:test";
import { logOrderKey, mergeLogBatch, newestLogEntries } from "../src/features/resource-detail/log-order";

// Failure modes: Kubernetes drops trailing zeros and may use an offset, so comparing the raw
// text misorders lines, and trimming by arrival drops the newest line of a slower Pod.
describe("log order", () => {
	const key = (line: string) => logOrderKey(line) ?? "";

	test("compares instants, not timestamp text", () => {
		expect(key("2026-06-29T10:00:01Z a") < key("2026-06-29T10:00:01.5Z b")).toBe(true);
		expect(key("2026-06-29T10:00:01.05Z a") < key("2026-06-29T10:00:01.5Z b")).toBe(true);
		expect(key("2026-06-29T12:00:01.25+02:00 a")).toBe(key("2026-06-29T10:00:01.250Z b"));
		expect(logOrderKey("no timestamp")).toBeUndefined();
	});

	test("merges a late line and keeps arrival order within an instant", () => {
		const entry = (line: string) => ({ line, order: key(line) });
		const first = mergeLogBatch([], [entry("2026-06-29T10:00:02Z a"), entry("2026-06-29T10:00:03Z b")], 0);
		const lines = mergeLogBatch(first, [entry("2026-06-29T10:00:03.0Z c"), entry("2026-06-29T10:00:01Z d")], 2);
		expect(lines.map((line) => line.message)).toEqual(["d", "a", "b", "c"]);
	});

	test("drops the oldest entries by time past the limit", () => {
		expect(newestLogEntries([{ order: "2" }, { order: "3" }, { order: "1" }], 2)).toEqual([{ order: "2" }, { order: "3" }]);
	});
});
