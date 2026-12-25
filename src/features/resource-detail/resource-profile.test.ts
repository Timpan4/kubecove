import { expect, test } from "bun:test";
import type { ProfileCondition, ProfileLink } from "@/lib/profile-types";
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

test("a linked object says why it needs attention", () => {
	const condition: ProfileCondition = { type: "Ready", status: "False", tone: "attention", reason: "DoesNotExist", message: "Secret does not exist" };
	const link: ProfileLink = { label: "Certificate", state: "found", message: "for Secret web-tls, mounted here", condition };
	const linkRow = (shown: ProfileLink) =>
		profileRows({ title: "", readAt: "", conditions: [], facts: [], links: [shown], notes: [] }, "utc")[0];
	expect(linkRow(link)).toMatchObject({
		badges: [{ label: "Ready: False", tone: "warning" }],
		note: "For Secret web-tls, mounted here. DoesNotExist · Secret does not exist",
	});
	expect(linkRow({ ...link, condition: { ...condition, stale: true } }).note).toBe("For Secret web-tls, mounted here.");
});
