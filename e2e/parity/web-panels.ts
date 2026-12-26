import { sharedActions, type WebActions } from "./web-action";

async function mapNode(page: import("playwright-core").Page, id: string) {
	const escaped = await page.evaluate((value) => CSS.escape(value), id);
	return page.locator(`.svelte-flow__node[data-id="${escaped}"]`);
}

const DETAIL_SEPARATOR = { name: "Resize details panel", exact: true } as const;

/** Map and table collapse, graph focus, and the detail splitter (`ResourceBrowser.svelte`, `OwnershipMap.svelte`, `DetailPanelFrame.svelte`). */
export const panelActions = {
	async panelControl(page, step) {
		await page.getByRole("button", { name: step.control, exact: true }).first().click();
	},
	async expectPanelControl(page, step) {
		const control = page.getByRole("button", { name: step.control, exact: true }).first();
		await control.waitFor({ state: step.present ? "attached" : "detached" });
	},
	async expectMapBesideTable(page) {
		await page.waitForFunction(() => {
			const map = document.querySelector(".svelte-flow")?.getBoundingClientRect();
			const table = document.querySelector('table[aria-label$="resource table"]')?.closest("aside")?.getBoundingClientRect();
			return map && table && map.right < table.left && map.top < table.bottom && map.bottom > table.top
				&& Math.abs(map.width / (map.width + table.width) - 0.42) < 0.01;
		});
	},
	async expectStickyResourceGroups(page) {
		const table = page.locator('table[aria-label$="resource table"]');
		await table.locator('[data-sticky="type-group"]').first().waitFor();
		await table.evaluate((element) => { element.closest(".scrollbar-classic")!.scrollTop = 16; });
		await page.waitForFunction(() => {
			const table = document.querySelector('table[aria-label$="resource table"]');
			const viewport = table?.closest(".scrollbar-classic");
			if (!viewport?.scrollTop) return false;
			let y = viewport.getBoundingClientRect().top;
			for (const selector of ["th", "[data-sticky=app-group]", "[data-sticky=type-group]"]) {
				const box = table?.querySelector(selector)?.getBoundingClientRect();
				if (!box || Math.abs(box.top - y) > 2) return false;
				y = box.bottom;
			}
			return true;
		});
		await table.evaluate((element) => { element.closest(".scrollbar-classic")!.scrollTop = 0; });
	},
	async expectMapAboveTable(page) {
		await page.waitForFunction(() => {
			const map = document.querySelector(".svelte-flow")?.getBoundingClientRect();
			const table = document.querySelector('table[aria-label$="resource table"]');
			const viewport = table?.closest(".scrollbar-classic")?.getBoundingClientRect();
			if (!table || !map || !viewport || map.top < 0 || map.height < 80 || map.bottom > viewport.top) return false;
			const header = table.querySelector("thead")?.getBoundingClientRect();
			if (!header) return false;
			const rows = Array.from(table.querySelectorAll('button[aria-label^="Open resource "]'));
			return rows.filter((row) => {
				const box = row.getBoundingClientRect();
				const x = box.left + box.width / 2;
				return box.height > 0 && box.top >= header.bottom && box.bottom <= Math.min(viewport.bottom, window.innerHeight)
					&& row.contains(document.elementFromPoint(x, box.top + 1))
					&& row.contains(document.elementFromPoint(x, box.bottom - 1));
			}).length >= 3;
		});
	},
	async expectSelectedRowVisible(page, step) {
		await page.waitForFunction((name) => {
			const row = document.querySelector("tr[data-resource-selected='true']");
			const button = row?.querySelector('button[aria-label^="Open resource "]');
			const viewport = row?.closest(".scrollbar-classic");
			if (!viewport || !button || button.getAttribute("aria-label") !== `Open resource ${name}`) return false;
			const box = button.getBoundingClientRect();
			const bounds = viewport.getBoundingClientRect();
			return box.top >= bounds.top && box.bottom <= Math.min(bounds.top + viewport.clientHeight, window.innerHeight)
				&& button.contains(document.elementFromPoint(box.left + box.width / 2, box.top + box.height / 2));
		}, step.name);
	},
	async skipGraph(page) {
		const skip = page.getByRole("button", { name: "skip graph", exact: true });
		await skip.focus();
		await skip.press("Enter");
	},
	async mapKey(page, step) {
		await page.keyboard.press(step.key);
	},
	...sharedActions(["expectMapFocus", "expectNoMapFocus"], async (page, step) => {
		const focused = await (await mapNode(page, step.id)).evaluate((node) => node === document.activeElement);
		if (focused !== (step.action === "expectMapFocus")) {
			const active = await page.evaluate(() => document.activeElement?.closest(".svelte-flow__node")?.getAttribute("data-id") ?? document.activeElement?.getAttribute("aria-label") ?? document.activeElement?.tagName ?? "none");
			throw new Error(`Graph node focus differs for ${step.id}; focused: ${active}`);
		}
	}),
	async panMap(page, step) {
		// Drag the pane from its center, as a pointer pan does (`panOnDrag`).
		const flow = page.locator(".svelte-flow.ownership-map-flow");
		const box = await flow.boundingBox();
		if (!box) throw new Error("Ownership map has no box to pan");
		const from = { x: box.x + box.width / 2, y: box.y + box.height / 2 };
		await page.mouse.move(from.x, from.y);
		await page.mouse.down();
		await page.mouse.move(from.x + step.dx, from.y + step.dy, { steps: 10 });
		await page.mouse.up();
	},
	async expectMapNodeStatus(page, step) {
		const node = await mapNode(page, step.id);
		await node.getByText(step.status, { exact: true }).waitFor({ state: "visible" });
		// Horizontal ellipsis is intentional. The font's vertical extent must fit the clip.
		await node.locator(".truncate").evaluateAll((labels) => {
			for (const label of labels) {
				const range = document.createRange();
				range.selectNodeContents(label);
				const ink = range.getBoundingClientRect();
				const box = label.getBoundingClientRect();
				if (ink.top < box.top - 0.5 || ink.bottom > box.bottom + 0.5) {
					throw new Error(`Map label "${label.textContent}" exceeds its vertical clip`);
				}
			}
		});
	},
	async expectMapNodeInView(page, step) {
		// xyflow's viewport is the `.svelte-flow` container. A node is in view when its box overlaps that box.
		const inView = await (await mapNode(page, step.id)).evaluate((node) => {
			const flow = node.closest(".svelte-flow");
			if (!flow) throw new Error("Graph node has no flow container");
			const a = node.getBoundingClientRect();
			const b = flow.getBoundingClientRect();
			return a.left < b.right && a.right > b.left && a.top < b.bottom && a.bottom > b.top;
		});
		if (inView !== step.inView) throw new Error(`Graph node ${step.id} in view is ${inView}, expected ${step.inView}`);
	},
	async clickMapControl(page, step) {
		await page.getByRole("button", { name: step.control, exact: true }).click();
	},
	async expectMapControlFocus(page, step) {
		const focused = await page.getByRole("button", { name: step.control, exact: true }).evaluate((node) => node === document.activeElement);
		if (!focused) throw new Error(`${step.control} is not focused`);
	},
	async expectMapZoom(page, step) {
		const scale = await page.locator(".svelte-flow__viewport").evaluate((node) => new DOMMatrixReadOnly(getComputedStyle(node).transform).a);
		if (scale.toFixed(2) !== step.zoom.toFixed(2)) throw new Error(`Map zoom is ${scale.toFixed(2)}, expected ${step.zoom.toFixed(2)}`);
	},
	async resizeDetail(page, step) {
		await page.getByRole("separator", DETAIL_SEPARATOR).focus();
		await page.keyboard.press(step.key);
	},
	async expectDetailResize(page, step) {
		const value = await page.getByRole("separator", DETAIL_SEPARATOR).getAttribute("aria-valuenow");
		if (value !== String(step.value)) throw new Error(`Detail splitter is ${value}, expected ${step.value}`);
	},
} satisfies Partial<WebActions>;
