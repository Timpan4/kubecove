import { expect, test } from "bun:test";
import type { RolloutObjectRef } from "@/lib/rollout-types";
import { isSameObject, resourceFromObject } from "./presentation";

test("a recreated Pod with the open Pod's name keeps its link", () => {
	const pod: RolloutObjectRef = { cluster: "a", apiVersion: "v1", kind: "Pod", namespace: "shop", name: "web-0", uid: "old" };
	const open = resourceFromObject(pod);
	expect(isSameObject(open, pod)).toBe(true);
	expect(isSameObject(open, { ...pod, uid: "new" })).toBe(false);
	expect(isSameObject(open, { ...pod, name: "web-1" })).toBe(false);
	// A row can come without a UID. Its name is all there is to compare.
	expect(isSameObject({ ...open, uid: undefined }, pod)).toBe(true);
});
