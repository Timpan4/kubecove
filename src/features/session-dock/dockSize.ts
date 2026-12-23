// Percent of the window height. Mirrored by `rust/gpui/src/inspector/dock.rs`.
export const DOCK_DEFAULT_SIZE = 40;
export const DOCK_MIN_SIZE = 20;
export const DOCK_MAX_SIZE = 70;
const DOCK_RESIZE_STEP = 2;

function clampDockSize(size: number): number {
	return Math.min(DOCK_MAX_SIZE, Math.max(DOCK_MIN_SIZE, size));
}

export function dockSizeFromPointer(bottom: number, clientY: number, windowHeight: number): number {
	if (windowHeight <= 0) return DOCK_DEFAULT_SIZE;
	return clampDockSize(((bottom - clientY) / windowHeight) * 100);
}

export function dockSizeFromKey(size: number, key: string): number | null {
	if (key === "ArrowUp") return clampDockSize(size + DOCK_RESIZE_STEP);
	if (key === "ArrowDown") return clampDockSize(size - DOCK_RESIZE_STEP);
	if (key === "Home") return DOCK_MIN_SIZE;
	if (key === "End") return DOCK_MAX_SIZE;
	return null;
}
