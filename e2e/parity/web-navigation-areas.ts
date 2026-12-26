import type { Page } from "playwright-core";
import type { WebActions } from "./web-action";
import type { Area } from "./contract-navigation-areas";
import { paletteButton, paletteInput } from "./web-locators";
import { sidebarRow } from "./web-sidebar-live";

const ROWS = {
	Fleet: ["Fleet"],
	Manifests: ["Manifests"],
} satisfies Record<Area, string[]>;
const PALETTE = {
	Fleet: "Fleet",
	Manifests: "Manifests",
} satisfies Record<Area, string>;

const heading = (page: Page, area: Area) => page.getByRole("heading", { level: 2, name: area, exact: true });

export const navigationAreasActions = {
	async openArea(page, { area }) {
		const row = sidebarRow(page, ROWS[area]);
		await row.click();
	},
	async openAreaFromPalette(page, { area }) {
		await paletteButton(page).click();
		await paletteInput(page).fill(PALETTE[area]);
		await page.getByRole("option", { name: PALETTE[area], exact: true }).and(page.locator('[aria-selected="true"]')).waitFor();
		await page.keyboard.press("Enter");
		await page.getByRole("dialog").waitFor({ state: "hidden" });
	},
	async expectArea(page, { area }) {
		await heading(page, area).waitFor();
		await sidebarRow(page, ROWS[area]).and(page.locator('[aria-selected="true"]')).waitFor();
	},
	async expectDetailArea(page, { section }) {
		const region = page.getByRole("tabpanel").getByRole("region", { name: section, exact: true });
		await region.scrollIntoViewIfNeeded();
		await region.waitFor();
	},
	async openAccessExplanation(page) {
		await page.getByRole("alert").getByRole("button", { name: "Explain access", exact: true }).press("Enter");
	},
	async expectAccessExplanation(page) {
		await page.getByRole("region", { name: "Access explanation", exact: true }).waitFor();
	},
} satisfies Partial<WebActions>;
