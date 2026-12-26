import type { Locator, Page } from "playwright-core";
import type { WebActions } from "./web-action";

const access = (page: Page) => page.getByRole("region", { name: "Access explanation", exact: true });
const capacity = (page: Page) => page.getByRole("region", { name: "Capacity", exact: true });
const block = (page: Page, title: string) => capacity(page).getByRole("group", { name: title, exact: true });

async function expectTexts(what: string, items: Locator, expected: string[]) {
	await items.nth(expected.length - 1).waitFor();
	const shown = (await items.allTextContents()).map((text) => text.trim());
	if (JSON.stringify(shown) !== JSON.stringify(expected)) throw new Error(`${what} shows ${JSON.stringify(shown)}`);
}

/** Web driver actions. Access explanation, the capacity chain and grouped topology. */
export const accessCapacityActions = {
	async configureAccessCapacity(page, step) {
		await page.evaluate(`import('/src/lib/tauri-dev-mock-access-capacity.ts').then(m => m.configureAccessCapacity(${JSON.stringify(step.state)}))`);
	},
	async explainAccess(page) {
		await page.getByRole("alert").getByRole("button", { name: "Explain access", exact: true }).click();
	},
	async recheckAccess(page) {
		await access(page).getByRole("button", { name: "Check again", exact: true }).click();
	},
	async explainRbacAction(page) {
		await access(page).getByRole("button", { name: "Explain access", exact: true }).click();
	},
	async expectNoAccessDecision(page) {
		// The button returns to its first state together with the removed answer.
		await access(page).getByRole("button", { name: "Explain access", exact: true }).waitFor();
		if (await access(page).getByRole("group").count() > 0) throw new Error("Access explanation still shows evidence for another action");
	},
	async expectAccessDecision(page, step) {
		for (const text of [step.decision, step.operation, step.summary]) await access(page).getByText(text, { exact: true }).waitFor();
	},
	async expectOlderAccessDecision(page, step) {
		await access(page).getByText(`Access check failed: ${step.error}`, { exact: true }).waitFor();
		await access(page).getByText(/^The decision above is older\. It was read .*\d.*\.$/).waitFor();
	},
	async expectAccessEvidence(page, step) {
		const item = access(page).getByRole("group", { name: step.title, exact: true });
		await item.getByText(step.label, { exact: true }).waitFor();
		await expectTexts(step.title, item.getByRole("listitem"), step.lines);
	},
	async expectAccessGaps(page, step) {
		await expectTexts("Not known", access(page).getByRole("group", { name: "Not known", exact: true }).getByRole("listitem"), step.texts);
	},
	async explainCapacity(page) {
		await capacity(page).getByRole("button", { name: "Explain capacity", exact: true }).click();
	},
	async refreshCapacity(page) {
		await capacity(page).getByRole("button", { name: "Refresh capacity", exact: true }).click();
	},
	async openCapacityEvidence(page) {
		const evidence = capacity(page).locator("summary").filter({ hasText: /^Evidence$/ });
		await evidence.focus();
		await page.keyboard.press("Enter");
	},
	async followCapacityDiagnosis(page, step) {
		await capacity(page).locator("p", { hasText: step.text }).getByRole("button", { name: "Show Diagnosis", exact: true }).click();
		await page.locator('[data-details-section="diagnosis"]').and(page.locator(":focus")).waitFor();
	},
	async expectCapacityBlock(page, step) {
		const rows = block(page, step.title).locator("dl > div");
		await rows.nth(step.rows.length - 1).waitFor();
		const shown = await rows.evaluateAll((items) => items.map((item) =>
			`${item.querySelector("dt")?.textContent?.trim()}: ${item.querySelector("dd > span")?.textContent?.trim()}`));
		if (JSON.stringify(shown) !== JSON.stringify(step.rows)) throw new Error(`${step.title} shows ${JSON.stringify(shown)}`);
	},
	async expectCapacityText(page, step) {
		await capacity(page).getByText(step.text, { exact: true }).first().waitFor();
	},
	async expectNoCapacityBlock(page, step) {
		await capacity(page).getByRole("button", { name: "Refresh capacity", exact: true }).waitFor();
		// Closed evidence hides its blocks, so look at those too.
		await capacity(page).getByRole("group", { name: step.title, exact: true, includeHidden: true }).waitFor({ state: "detached" });
	},
	async openCapacityObject(page, step) {
		await capacity(page).getByRole("button", { name: step.label, exact: true }).first().click();
	},
} satisfies Partial<WebActions>;
