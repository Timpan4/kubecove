import type { Page } from "playwright-core";
import type { WebActions } from "./web-action";
import type { Area } from "./contract-navigation-areas";
import { paletteButton, paletteInput } from "./web-locators";
import { openPage } from "./web-shell";
import { sidebarRow } from "./web-sidebar-live";

const ROWS = {
	Fleet: ["Fleet"],
	Manifests: ["Manifests"],
	Definitions: ["GitOps", "Definitions"],
	Administration: ["GitOps", "Administration"],
	"Install chart": ["Helm"],
} satisfies Record<Area, string[]>;
const PALETTE = {
	Fleet: "Fleet",
	Manifests: "Manifests",
	Definitions: "GitOps › Definitions",
	Administration: "GitOps › Administration",
	"Install chart": "Helm › Install chart",
} satisfies Record<Area, string>;

const heading = (page: Page, area: Area) => page.getByRole("heading", { level: 2, name: area, exact: true });

/** A page opened from elsewhere leaves its branch folded and marks the branch instead. */
async function unfold(page: Page, area: Area) {
	if (ROWS[area].length === 1) return;
	const branch = sidebarRow(page, ROWS[area].slice(0, 1));
	if (await branch.getAttribute("aria-expanded") === "false") await branch.getByRole("button").click();
}

export const navigationAreasActions = {
	async openArea(page, { area }) {
		if (area === "Install chart") {
			await openPage(page, "Helm");
			await page.getByRole("button", { name: area, exact: true }).press("Enter");
			// The button is gone, so the page has to take the keyboard focus.
			await heading(page, area).and(page.locator(":focus")).waitFor();
			return;
		}
		const row = sidebarRow(page, ROWS[area]);
		await unfold(page, area);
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
		await unfold(page, area);
		await sidebarRow(page, ROWS[area]).and(page.locator('[aria-selected="true"]')).waitFor();
	},
	async backToGitOps(page, step) {
		await page.getByRole("button", { name: /^(Back to GitOps|GitOps in .+)$/ }).press("Enter");
		await page.getByRole("heading", { level: 2, name: "GitOps", exact: true }).waitFor();
		const opener = step.opener === "row" ? sidebarRow(page, ["GitOps", step.page]) : page.getByRole("button", { name: step.page, exact: true });
		await opener.and(page.locator(":focus")).waitFor();
	},
	async expectDetailArea(page, { section }) {
		const region = page.getByRole("tabpanel").getByRole("region", { name: section, exact: true });
		await region.scrollIntoViewIfNeeded();
		await region.waitFor();
	},
	async expectHelmReleaseOperations(page) {
		await page.getByRole("region", { name: "Release operations", exact: true }).waitFor();
	},
	async openAccessExplanation(page) {
		await page.getByRole("alert").getByRole("button", { name: "Explain access", exact: true }).press("Enter");
	},
	async expectAccessExplanation(page) {
		await page.getByRole("region", { name: "Access explanation", exact: true }).waitFor();
	},
} satisfies Partial<WebActions>;
