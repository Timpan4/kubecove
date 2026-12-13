import { escapeRegExp, paletteButton, paletteInput } from "./web-locators";
import type { WebActions } from "./web-action";
import type { Page } from "playwright-core";
export const paletteActions = {
	async openPalette(page, step) {
		// The palette's window shortcut listener mounts with the header's search button.
		const button = paletteButton(page);
		await button.waitFor();
		if (step.via === "shortcut") await page.keyboard.press("ControlOrMeta+K");
		else await button.click();
		await page.getByRole("dialog").waitFor();
	},
	async searchPalette(page, step) {
		await paletteInput(page).fill(step.value);
	},
	async filterPalette(page, step) {
		const tab = page.getByRole("dialog").getByRole("button", { name: step.filter, exact: true });
		await tab.click();
		if (await tab.getAttribute("aria-pressed") !== "true") throw new Error("Palette filter did not change");
	},
	async togglePalettePreview(page) {
		const toggle = page.getByRole("dialog").getByRole("button", { name: /^(Hide preview|Preview)$/ });
		await toggle.getByText(/Alt \+ P|⌥ P/).waitFor();
		await toggle.click();
	},
	async expectPalettePreview(page, step) {
		const preview = page.getByRole("dialog").getByRole("region", { name: "Selection preview" });
		if (step.title) await preview.getByRole("heading", { name: step.title, exact: true }).waitFor();
		else await preview.waitFor({ state: "hidden" });
	},
	async openPalettePreview(page) {
		await page.getByRole("dialog").getByRole("region", { name: "Selection preview" }).getByRole("button").click();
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
		await paletteInput(page).waitFor();
		const dialog = page.getByRole("dialog");
		const actions = dialog.getByRole("group", { name: "Actions", exact: true });
		await actions.getByText("Actions", { exact: true }).waitFor();
		if (await dialog.locator('[role="group"] [role="group"]').count()) throw new Error("Palette options have nested groups");
		await dialog.getByRole("group", { name: "Go to", exact: true }).getByRole("option").first().waitFor();
		await page.waitForFunction(() => {
			const list = document.querySelector('[role="dialog"] [role="listbox"]');
			const group = list?.querySelector('[role="group"][aria-label="Actions"]');
			const heading = group?.firstElementChild;
			const item = group?.querySelector('[role="option"]');
			const destination = list?.querySelector('[role="group"][aria-label="Go to"] [role="option"]');
			if (!list || !heading || heading.textContent?.trim() !== "Actions" || !item || !destination || list.querySelector('[role="option"]') !== item) return false;
			const title = heading.getBoundingClientRect();
			const first = item.getBoundingClientRect();
			const viewport = list.getBoundingClientRect();
			return title.height > 0 && title.top >= viewport.top && title.bottom <= first.top &&
				first.height > 0 && first.top >= viewport.top && first.bottom <= viewport.bottom &&
				destination.getBoundingClientRect().top >= first.bottom;
		});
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
