import { expect, test } from "bun:test";
import { evidenceWindow } from "../src/features/resource-detail/evidence-window";

test("the window spans dated evidence in whole seconds", () => {
	expect(evidenceWindow(["2026-06-29T10:05:00.200Z", undefined, "not a time", "2026-06-29T12:01:30.900+02:00"]))
		.toEqual({ start: "2026-06-29T10:00:30Z", end: "2026-06-29T10:06:01Z" });
	expect(evidenceWindow([undefined, "soon"])).toBeUndefined();
});
