import type { Locator, Page } from "playwright-core";
import type { WebActions } from "./web-action";
import { tabTo } from "./web-keyboard";
import { resourceRow } from "./web-resource-table";

const dialog = (page: Page) => page.getByRole("dialog", { name: "Named views", exact: true });
const button = (scope: Page | Locator, name: string) => scope.getByRole("button", { name, exact: true });
const queryFilters = (page: Page) => page.getByRole("group", { name: "Local filters", exact: true });
const notice = (page: Page) => page.getByRole("region", { name: "Named view", exact: true });

async function use(page: Page, control: Locator, via: "pointer" | "keyboard") {
	if (via === "pointer") return control.click();
	await tabTo(page, control);
	await page.keyboard.press("Enter");
}

/** Waits until `read` gives exactly `want`, so a list that still updates is not read early. */
async function expectList(what: string, read: () => Promise<string[]>, want: readonly string[]) {
	const deadline = Date.now() + 5000;
	for (;;) {
		const found = await read();
		if (JSON.stringify(found) === JSON.stringify(want)) return;
		if (Date.now() > deadline) throw new Error(`${what} were ${JSON.stringify(found)}`);
		await new Promise((resolve) => setTimeout(resolve, 50));
	}
}

function tableViewport() {
	const table = Array.from(document.querySelectorAll("table")).find((candidate) => candidate.querySelector('button[aria-label="Sort by Name"]'));
	let element = table?.parentElement ?? null;
	while (element && element.scrollHeight <= element.clientHeight) element = element.parentElement;
	return element;
}

export const namedViewActions = {
	async openNamedViews(page, step) {
		await use(page, button(page, "Named views"), step.via);
		await dialog(page).waitFor();
	},
	async closeNamedViews(page) {
		await dialog(page).getByRole("button", { name: "Close", exact: true }).last().click();
		await dialog(page).waitFor({ state: "detached" });
	},
	async escapeNamedViews(page, step) {
		await page.keyboard.press("Escape");
		if (step.open) await dialog(page).getByRole("textbox", { name: /^New name for / }).waitFor({ state: "detached" });
		await dialog(page).waitFor({ state: step.open ? "visible" : "detached" });
	},
	async saveNamedView(page, step) {
		const name = dialog(page).getByRole("textbox", { name: "View name", exact: true });
		await name.fill(step.name);
		if (step.via === "keyboard") await name.press("Enter");
		else await button(dialog(page), "Save current view").click();
	},
	async openNamedView(page, step) {
		await use(page, button(dialog(page), `Open view ${step.name}`), step.via);
	},
	async renameNamedView(page, step) {
		await use(page, button(dialog(page), `Rename view ${step.name}`), step.via);
		const name = dialog(page).getByRole("textbox", { name: `New name for ${step.name}`, exact: true });
		// Renaming starts in the field, so the keyboard path types without moving focus.
		await page.waitForFunction((label) => document.activeElement?.getAttribute("aria-label") === label, `New name for ${step.name}`);
		await name.fill(step.to);
		if (!step.save) return;
		if (step.via === "keyboard") await page.keyboard.press("Enter");
		else await button(dialog(page), "Save name").click();
	},
	async deleteNamedView(page, step) {
		await use(page, button(dialog(page), `Delete view ${step.name}`), step.via);
		const confirm = button(dialog(page), "Delete view");
		if (step.via === "pointer") return confirm.click();
		await confirm.and(page.locator(":focus")).waitFor();
		await page.keyboard.press("Enter");
	},
	async expectNamedViews(page, step) {
		const names = async () => (await dialog(page).getByRole("button", { name: /^Open view / }).evaluateAll((buttons) => buttons.map((item) => item.getAttribute("aria-label") ?? ""))).map((label) => label.replace(/^Open view /, ""));
		await expectList("Named views", names, step.names);
	},
	async expectNamedViewsText(page, step) {
		await dialog(page).getByText(step.text, { exact: true }).waitFor();
	},
	async expectNoNamedViewsText(page, step) {
		await dialog(page).getByText(step.text, { exact: true }).waitFor({ state: "detached" });
	},
	async expectNamedViewNotice(page, step) {
		const title = `Opened from view "${step.name}"`;
		await notice(page).getByText(step.changed ? `${title} · modified` : title, { exact: true }).waitFor();
		const state = step.changed ? "visible" : "detached";
		await notice(page).getByText("· modified", { exact: true }).waitFor({ state });
		await button(notice(page), "Restore view").waitFor({ state });
		await expectList("View notices", async () => (await notice(page).getByRole("listitem").allTextContents()).map((text) => text.trim()), step.notices);
	},
	async restoreNamedView(page, step) {
		await use(page, button(notice(page), "Restore view"), step.via);
	},
	async expectNoNamedViewNotice(page) {
		await notice(page).waitFor({ state: "detached" });
	},
	async chooseQueryPreset(page, step) {
		await use(page, button(page, step.name), step.via);
		await button(page, step.name).and(page.locator('[aria-pressed="true"]')).waitFor();
	},
	async expectQueryFilters(page, step) {
		const terms = async () => (await queryFilters(page).getByRole("button").allTextContents()).map((text) => text.trim());
		await expectList("Local filters", terms, step.terms);
	},
	async removeQueryFilter(page, step) {
		const label = `Remove filter ${step.term}`;
		const labels = await queryFilters(page).getByRole("button").evaluateAll((buttons) => buttons.map((item) => item.getAttribute("aria-label") ?? ""));
		await use(page, button(page, label), step.via);
		if (step.via !== "keyboard") return;
		// Focus goes to the next filter, or the one before the last, and to the search box after the only one.
		const position = labels.indexOf(label);
		const next = labels[position + 1] ?? labels[position - 1] ?? "Search resources";
		await page.waitForFunction((want) => document.activeElement?.getAttribute("aria-label") === want, next);
	},
	async expectQueryText(page, step) {
		await page.getByText(step.text, { exact: true }).waitFor();
	},
	async scrollResourceTable(page, step) {
		await page.evaluate(`(${tableViewport})().scrollTop = ${step.top}`);
	},
	async expectResourceTableScroll(page, step) {
		await page.waitForFunction(`Math.abs((${tableViewport})().scrollTop - ${step.top}) <= 2`).catch(async () => {
			throw new Error(`The resource table is scrolled to ${await page.evaluate(`(${tableViewport})().scrollTop`)}`);
		});
	},
	async expectRowReturned(page, step) {
		const row = resourceRow(page, step).and(page.locator('[aria-current="true"]'));
		await row.waitFor();
		const control = button(row, `Open resource ${step.name}`).and(page.locator(":focus"));
		await control.waitFor();
		// The table settles over two frames, and focusing the row does not scroll to it.
		await page.evaluate(() => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(() => requestAnimationFrame(resolve)))));
		const box = await control.boundingBox();
		const view = await page.evaluate<{ top: number; bottom: number }>(`(() => { const { top, bottom } = (${tableViewport})().getBoundingClientRect(); return { top, bottom }; })()`);
		if (!box || box.y < view.top || box.y + box.height > view.bottom) throw new Error(`The returned row is outside the table: ${JSON.stringify({ box, view })}`);
	},
} satisfies Partial<WebActions>;
