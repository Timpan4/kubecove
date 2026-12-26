import { escapeRegExp } from "./web-locators";
import type { WebActions } from "./web-action";
import { revisionButton } from "./web-delivery-helpers";
import { expectDetailScroll, expectResourceEvent } from "./web-detail-scroll";
import type { Locator, Page } from "playwright-core";
async function openDetailTab(page: Page, name: string) {
	const tab = page.getByRole("tab", { name, exact: true });
	if (name === "YAML") {
		const exposed = (el: Element) => {
			const rect = el.getBoundingClientRect();
			return el.contains(document.elementFromPoint(rect.right - 3, rect.top + rect.height / 2));
		};
		await tab.waitFor();
		const arrow = page.getByRole("button", { name: "Scroll tabs right", exact: true });
		while (!await tab.evaluate(exposed)) {
			const before = await tab.evaluate(el => el.getBoundingClientRect().right);
			if (!await arrow.isVisible() || !await arrow.isEnabled()) throw new Error("YAML is clipped at the end of the tab strip");
			await arrow.focus();
			await page.keyboard.press("Enter");
			const after = await tab.evaluate(el => el.getBoundingClientRect().right);
			if (after >= before) throw new Error("The inspector tab strip did not advance");
			if (await tab.evaluate(exposed)) {
				await page.waitForFunction(button => button?.matches(':disabled, [aria-disabled="true"]'), await arrow.elementHandle());
				if (!await arrow.evaluate(button => button === document.activeElement)) throw new Error("The tab strip lost keyboard focus at the right edge");
			}
		}
	}
	await tab.click();
}

/** Details metadata controls are matched by visible text, the same text the native driver labels. */
export const detailsActions = {
	async clickDetailControl(page, step) {
		// A link that shows only an object's name states its kind in the accessible name.
		await page.getByText(step.label, { exact: true }).or(page.getByRole("button", { name: step.label, exact: true })).first().click();
	},
	async showYaml(page) {
		await openDetailTab(page, "YAML");
	},
	async expectYaml(page, step) {
		// Resource details can supply preview text before the YAML command finishes.
		const selector = '[role="tabpanel"]:not([hidden]) [data-resource-yaml][aria-busy="false"] .cm-content';
		await page.locator(selector).waitFor({ state: "visible" });
		// The editor can render only a slice of its document. Use the same view as the lint driver.
		await page.waitForFunction(({ selector, fragments }) => {
			type Content = HTMLElement & { cmTile?: { root: { view: { state: { doc: { toString(): string } } } } } };
			const text = document.querySelector<Content>(selector)?.cmTile?.root.view.state.doc.toString();
			return text !== undefined && fragments.every(fragment => text.includes(fragment));
		}, { selector, fragments: step.contains });
	},
	async showTab(page, step) {
		await openDetailTab(page, step.tab);
	},
	async filterEvents(page, step) {
		await page.getByRole("radiogroup", { name: "Filter events by type" }).getByRole("radio", { name: step.filter, exact: true }).click();
	},
	async expectDetailScroll(page, step) {
		await expectDetailScroll(page, step.view);
	},
	async expectEventCount(page, step) {
		if (step.count) await eventRows(page).nth(step.count - 1).waitFor();
		await eventRows(page).nth(step.count).waitFor({ state: "detached" });
	},
	async expectEvent(page, step) {
		await expectResourceEvent(page, step);
	},
	async expectRevisionStatus(page, step) {
		const pane = page.getByRole("tabpanel");
		await pane.getByText(step.text, { exact: true }).waitFor();
		await pane.getByText("Permission denied to list ControllerRevisions.", { exact: true }).waitFor({ state: step.forbidden ? "visible" : "hidden" });
	},
	async selectRevision(page, step) {
		const row = revisionButton(page, step.label);
		if (!step.belowFold) return row.click();
		// Scroll the outer inspector to the list, never the offscreen row.
		const list = row.locator("..");
		await list.scrollIntoViewIfNeeded();
		await list.hover();
		const distance = await row.evaluate(el => {
			const box = el.getBoundingClientRect();
			const list = el.parentElement?.getBoundingClientRect();
			if (!list) throw new Error("Missing revision list");
			if (box.top < list.bottom) throw new Error("Revision must start below the scrollable history");
			return box.top + box.height / 2 - (list.top + list.height / 2);
		});
		await page.mouse.wheel(0, distance);
		const point = await page.waitForFunction(el => {
			if (!el?.parentElement) return false;
			const list = el.parentElement.getBoundingClientRect();
			const box = el.getBoundingClientRect();
			const x = box.left + box.width / 2;
			const y = box.top + box.height / 2;
			return x >= list.left && x < list.right && y >= list.top && y < list.bottom &&
				el.contains(document.elementFromPoint(x, y)) && { x, y };
		}, await row.elementHandle());
		const center = await point.jsonValue();
		if (!center) throw new Error("Scrolled revision is unreachable");
		await page.mouse.click(center.x, center.y);
	},
	async expectRevisionDiff(page, step) {
		const header = page.locator("div.border-b").filter({ hasText: "compared with" });
		await header.locator("span.font-medium", { hasText: new RegExp(`^${escapeRegExp(step.selected)}$`) }).waitFor();
		await header.getByRole("combobox", { name: "Comparison revision" }).filter({ hasText: new RegExp(`^\\s*${escapeRegExp(step.comparison)}\\s*$`) }).waitFor();
		const diff = page.getByRole("tabpanel").locator("pre");
		await containsLines(diff, step.contains);
		await diff.scrollIntoViewIfNeeded();
		if (!await diff.evaluate(el => {
			const rect = el.getBoundingClientRect();
			return el.contains(document.elementFromPoint(rect.x + rect.width / 2, rect.y + rect.height / 2));
		})) throw new Error("Revision diff is unreachable in the inspector");
		if (step.contains.some(line => line.includes("@sha256:"))) {
			const panel = page.getByRole("tabpanel", { name: "Revisions" });
			const selected = panel.getByRole("button", { pressed: true }).filter({ hasText: step.selected });
			await selected.waitFor();
			const layout = await panel.evaluate((pane) => {
				const button = pane.querySelector('button[aria-pressed="true"]');
				const pre = pane.querySelector("pre");
				if (!button || !pre) throw new Error("Missing revision selection or diff");
				const list = button.parentElement?.getBoundingClientRect();
				const card = pre.parentElement?.getBoundingClientRect();
				const rem = parseFloat(getComputedStyle(document.documentElement).fontSize);
				const stacked = pane.clientWidth < 38 * rem;
				return { fits: pre.scrollWidth <= pre.clientWidth, placed: list && card && (stacked ? list.bottom <= card.top : list.right <= card.left) };
			});
			if (!layout.fits || !layout.placed) throw new Error("Revision list or image digest does not fit the inspector");
		}
	},
	async reviewAction(page, step) {
		await page.getByRole("button", { name: step.label, exact: true }).click();
	},
	async editReplicas(page, step) {
		await page.locator('[data-resource-action="replicas"]').getByRole("button", { name: "Edit", exact: true }).click();
		await page.getByRole("spinbutton", { name: "Desired replicas" }).fill(step.value);
	},
	async expectReview(page, step) {
		const dialog = page.getByRole("dialog");
		await dialog.getByRole("heading", { name: step.title, exact: true }).waitFor();
		await dialog.getByText(step.description, { exact: true }).waitFor();
		await containsLines(dialog.getByLabel("Server result diff"), step.contains);
	},
	// Forced, so a disabled control is clicked like a user would and must do nothing.
	async executeReview(page) {
		await page.getByRole("dialog").getByRole("button", { name: /^(Apply|Delete \w+)$/ }).click({ force: true });
	},
	async closeReview(page) {
		await page.getByRole("dialog").getByRole("button", { name: "Cancel", exact: true }).click();
	},
	async expectNoReview(page) {
		await page.getByRole("dialog").waitFor({ state: "detached" });
	},
	async expectActionResult(page, step) {
		await page.getByRole("status").filter({ hasText: new RegExp(`^${escapeRegExp(step.text)}$`) }).waitFor();
	},
	async expectNoActionResult(page) {
		if (await page.locator('p[role="status"].text-emerald-300').count()) throw new Error("An action result is shown");
	},
	async editYaml(page) {
		await page.getByRole("button", { name: "Edit YAML", exact: true }).click({ force: true });
	},
	async applyYaml(page) {
		await page.getByRole("button", { name: "Apply", exact: true }).click({ force: true });
	},
	async dryRunYaml(page) {
		await page.getByRole("button", { name: "Dry run", exact: true }).click();
	},
	async expectDryRun(page, step) {
		await containsLines(page.locator("div.font-mono.text-xs.leading-relaxed"), step.contains);
	},
	async expectYamlNotice(page, step) {
		await page.getByText(step.title, { exact: true }).first().waitFor();
	},
	async expectNoYamlNotice(page, step) {
		if (await page.getByText(step.title, { exact: true }).count()) throw new Error(`${step.title} is shown`);
	},
	async draftNoticeAction(page, step) {
		await page.getByRole("alert").getByRole("button", { name: step.choice, exact: true }).click();
	},
	async expectYamlReadOnly(page) {
		await page.getByRole("button", { name: "Edit YAML", exact: true }).waitFor();
		if (await page.getByRole("button", { name: "Dry run", exact: true }).count()) throw new Error("The YAML draft editor opened");
	},
} satisfies Partial<WebActions>;

/** Event rows in the Events tab: each starts with its `<time>`. */
function eventRows(page: Page) { return page.locator("article[data-event-row]:has(> time[datetime])"); }

/** Waits until the element's rendered lines include every expected diff line. */
async function containsLines(locator: Locator, lines: string[]) {
	const element = await locator.first().elementHandle();
	await locator.page().waitForFunction(({ element, expected }) => {
		// biome-ignore lint/performance/useDomNodeTextContent: the YAML dry-run diff renders each line as a block <div>, so only rendered text keeps one line per row.
		const rendered = element instanceof HTMLElement ? element.innerText.split("\n") : [];
		return expected.every((line) => rendered.includes(line));
	}, { element, expected: lines });
}
