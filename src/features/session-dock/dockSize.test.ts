import { expect, test } from "bun:test";
import { DOCK_MAX_SIZE, DOCK_MIN_SIZE, dockSizeFromKey, dockSizeFromPointer } from "./dockSize";

test("the dock edge follows the pointer and stops at both limits", () => {
	expect(dockSizeFromPointer(970, 470, 1000)).toBe(50);
	expect(dockSizeFromPointer(970, 0, 1000)).toBe(DOCK_MAX_SIZE);
	expect(dockSizeFromPointer(970, 960, 1000)).toBe(DOCK_MIN_SIZE);
});

test("arrow keys, Home and End resize within the limits and other keys pass through", () => {
	expect(dockSizeFromKey(40, "ArrowUp")).toBe(42);
	expect(dockSizeFromKey(DOCK_MIN_SIZE, "ArrowDown")).toBe(DOCK_MIN_SIZE);
	expect(dockSizeFromKey(40, "Home")).toBe(DOCK_MIN_SIZE);
	expect(dockSizeFromKey(40, "End")).toBe(DOCK_MAX_SIZE);
	expect(dockSizeFromKey(40, "Tab")).toBeNull();
});
