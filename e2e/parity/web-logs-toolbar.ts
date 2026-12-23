import type { Page } from "playwright-core";

type Box = { x: number; y: number; width: number; height: number };
const actionLabels = { Live: "Pause", Paused: "Resume", Snapshot: "Reload" } as const;

function disjoint(a: Box, b: Box): boolean {
	return a.x + a.width <= b.x || b.x + b.width <= a.x || a.y + a.height <= b.y || b.y + b.height <= a.y;
}

function inside(inner: Box, outer: Box): boolean {
	return inner.x >= outer.x && inner.x + inner.width <= outer.x + outer.width &&
		inner.y >= outer.y && inner.y + inner.height <= outer.y + outer.height;
}

export async function expectLogToolbarFit(page: Page, state: keyof typeof actionLabels): Promise<void> {
	const tabpanel = page.getByRole("tabpanel");
	const status = tabpanel.locator("[data-log-status]").filter({ hasText: state });
	const controls = {
		container: page.getByRole("combobox", { name: "Log container", exact: true }),
		previous: page.getByRole("button", { name: "Previous container", exact: true }),
		tail: page.getByRole("button", { name: "Log tail and time window", exact: true }),
		action: tabpanel.getByRole("button", { name: actionLabels[state], exact: true }),
	};
	// The detail panel is the inspector section around the tab panel.
	const panel = tabpanel.locator("xpath=ancestor::section[1]");
	const boxes: Record<string, Box> = {};
	for (const [name, locator] of Object.entries({ panel, status, ...controls })) {
		await locator.waitFor();
		const box = await locator.boundingBox();
		if (!box) throw new Error(`Log toolbar ${name} has no box`);
		boxes[name] = box;
	}
	const clipped = await status.evaluate((node) => {
		const box = node.getBoundingClientRect();
		let left = Math.max(0, box.left);
		let top = Math.max(0, box.top);
		let right = Math.min(innerWidth, box.right);
		let bottom = Math.min(innerHeight, box.bottom);
		for (let parent = node.parentElement; parent; parent = parent.parentElement) {
			const style = getComputedStyle(parent);
			const rect = parent.getBoundingClientRect();
			if (style.overflowX !== "visible") {
				left = Math.max(left, rect.left + parent.clientLeft);
				right = Math.min(right, rect.left + parent.clientLeft + parent.clientWidth);
			}
			if (style.overflowY !== "visible") {
				top = Math.max(top, rect.top + parent.clientTop);
				bottom = Math.min(bottom, rect.top + parent.clientTop + parent.clientHeight);
			}
		}
		const range = document.createRange();
		return [...node.children].some((part) => {
			if (!part.textContent?.trim()) return false;
			range.selectNodeContents(part);
			const fragments = [...range.getClientRects()];
			return !fragments.length || part.scrollWidth > part.clientWidth ||
				fragments.some((r) => r.left < left - 1 || r.right > right + 1 || r.top < top - 1 || r.bottom > bottom + 1);
		});
	});
	if (clipped || !/· \d+ lines?/.test(await status.textContent() ?? "")) throw new Error("Missing or clipped log status");
	// "Apply range" closes its popover, which covers the toolbar until its exit animation ends.
	await page.locator('[data-slot="popover-content"][data-state="closed"]').waitFor({ state: "detached" });
	for (const [name, control] of Object.entries(controls)) {
		if (!await control.evaluate(el => {
			const rect = el.getBoundingClientRect();
			const xs = [rect.left + 4, rect.x + rect.width / 2, rect.right - 4];
			return [rect.top + 3, rect.top + rect.height / 2, rect.bottom - 3]
				.every(y => xs.every(x => el.contains(document.elementFromPoint(x, y))));
		})) throw new Error(`Inspector obscures the log ${name} control`);
	}
	const names = ["status", ...Object.keys(controls)];
	for (const [index, name] of names.entries()) {
		if (!inside(boxes[name], boxes.panel) || !boxes[name].width) throw new Error(`Log ${name} leaves the detail panel: ${JSON.stringify(boxes)}`);
		for (const other of names.slice(index + 1)) {
			if (!disjoint(boxes[name], boxes[other])) throw new Error(`Log ${name} overlaps ${other}: ${JSON.stringify(boxes)}`);
		}
	}
}
