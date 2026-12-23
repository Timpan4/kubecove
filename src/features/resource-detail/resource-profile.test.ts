import { expect, test } from "bun:test";
import type { ProfileCondition } from "@/lib/profile-types";
import { profileRows } from "./resource-profile";

const ready: ProfileCondition = { type: "Ready", status: "True", tone: "good", reason: "Ready", message: "Up to date" };
const conditionRow = (condition: ProfileCondition) =>
	profileRows({ title: "", readAt: "", conditions: [condition], facts: [], links: [], notes: [] }, "utc")[0];

test("a condition for an earlier generation does not read as current", () => {
	expect(conditionRow({ ...ready, stale: true })).toEqual({
		label: "Ready",
		badges: [{ label: "True", tone: "neutral" }, { label: "Earlier generation", tone: "warning" }],
		note: "Ready · Up to date",
	});
	expect(conditionRow(ready).badges).toEqual([{ label: "True", tone: "success" }]);
});
