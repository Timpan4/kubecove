import { expect, test } from "bun:test";
import { podStateFromRead } from "./podIdentity";

test("a Pod with the same name and another UID is a replacement", () => {
	expect(podStateFromRead("a", "a")).toBe("current");
	expect(podStateFromRead("a", "b")).toBe("replaced");
});

test("a missing UID on either side is never reported as the same Pod", () => {
	expect(podStateFromRead(undefined, "a")).toBe("unknown");
	expect(podStateFromRead("a", undefined)).toBe("unknown");
});
