import { escapeRegExp } from "./web-locators";
import type { WebActions } from "./web-action";
import type { Page } from "playwright-core";
export const paletteActions = {
	async openPalette(page, step) {
		// The palette's window shortcut listener mounts with the header's search button.
		const button = page.getByRole("button", { name: "Search views, namespaces, resources, and actions", exact: true });
		await button.waitFor();
		if (step.via === "shortcut") await page.keyboard.press("ControlOrMeta+K");
		else await button.click();
		await page.getByRole("dialog").waitFor();
	},
	async searchPalette(page, step) {
		await page.getByPlaceholder("Search views, namespaces, resources, and actions...").fill(step.value);
	},
	async expectPaletteResource(page, step) {
		await paletteResource(page, step).waitFor();
	},
	async expectNoPaletteResource(page, step) {
		if (await paletteResource(page, step).count()) throw new Error(`${step.name} is a palette result`);
	},
	async choosePaletteResource(page, step) {
		await paletteResource(page, step).click();
	},
	async expectPaletteEntry(page, step) {
		await page.getByRole("option", { name: step.label, exact: true }).waitFor();
	},
	async expectPaletteActions(page) {
		await page.getByText("Search resources & actions", { exact: true }).waitFor();
		await page.getByPlaceholder("Search views, namespaces, resources, and actions...").waitFor();
		const dialog = page.getByRole("dialog");
		const actions = dialog.getByRole("group", { name: "Actions", exact: true });
		await actions.getByText("Actions", { exact: true }).waitFor();
		const first = actions.getByRole("option").first();
		await first.waitFor();
		if (!await first.evaluate((item) => {
			const list = item.closest('[role="listbox"]');
			return list && list.querySelector('[role="option"]') === item &&
				item.getBoundingClientRect().top >= list.getBoundingClientRect().top &&
				item.getBoundingClientRect().bottom <= list.getBoundingClientRect().bottom;
		})) throw new Error("Actions must be visible first without scrolling");
	},
	async expectPaletteActionRow(page, step) {
		await page.getByRole("tab", { name: "Actions", selected: true }).waitFor();
		await page.locator(`[data-resource-action="${step.row}"]`).waitFor();
		if (await page.locator("[data-resource-action]").count() !== 1) {
			throw new Error(`Expected only the ${step.row} action`);
		}
	},
	async expectNoPaletteEntry(page, step) {
		if (await page.getByRole("option", { name: step.label, exact: true }).count()) throw new Error(`${step.label} is a palette result`);
	},
	async choosePaletteEntry(page, step) {
		await page.getByRole("option", { name: step.label, exact: true }).click();
	},
} satisfies Partial<WebActions>;

type Identity = { kind: string; name: string; namespace: string };
/** A palette resource result: its name, then cluster, namespace and kind. */
function paletteResource(page: Page, step: Identity) {
	const row = page.getByRole("option").filter({ has: page.locator("span.truncate", { hasText: new RegExp(`^${escapeRegExp(step.name)}$`) }) }).filter({ has: page.getByText(step.kind, { exact: true }) });
	return step.namespace ? row.filter({ has: page.getByText(step.namespace, { exact: true }) }) : row;
}
