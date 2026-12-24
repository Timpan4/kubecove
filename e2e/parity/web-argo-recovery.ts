import type { Page } from "playwright-core";
import type { WebActions } from "./web-action";
import { escapeRegExp } from "./web-locators";

const panel = (page: Page) => page.getByRole("tabpanel");
const review = (page: Page) => page.getByRole("region", { name: "Review Argo CD operation" });
const resourceActions = (page: Page) => page.getByRole("region", { name: "Resource actions", exact: true });
const recovery = (page: Page) => page.getByRole("region", { name: "Recovery", exact: true });

export const argoRecoveryActions = {
	async configureArgoRecovery(page, step) {
		await page.evaluate(`import('/src/lib/tauri-dev-mock-argo-recovery.ts').then(m => m.configureArgoRecovery(${JSON.stringify(step.state)}))`);
	},
	async expectArgoSubmissions(page, step) {
		const sent = await page.evaluate("import('/src/lib/tauri-dev-mock-argo-recovery.ts').then(m => m.argoRecoverySubmissions())");
		if (sent !== step.count) throw new Error(`Argo CD received ${String(sent)} submissions, expected ${step.count}`);
	},
	async reviewArgoRecovery(page, step) {
		await panel(page).getByRole("button", { name: step.control, exact: true }).click();
	},
	async expectArgoRecoveryControl(page, step) {
		const control = panel(page).getByRole("button", { name: step.control, exact: true, disabled: step.shown ? !step.enabled : undefined });
		await control.waitFor({ state: step.shown ? "visible" : "detached" });
	},
	async expectArgoRevisionOverride(page, step) {
		await panel(page).getByRole("button", { name: "Sync options", exact: true }).click();
		await page.getByRole("textbox", { name: "Revision override", exact: true, disabled: !step.enabled }).waitFor();
		await page.getByText(step.note, { exact: true }).waitFor();
		await page.keyboard.press("Escape");
	},
	async expectArgoReviewFacts(page, step) {
		const section = review(page).getByRole("group", { name: step.section, exact: true });
		await section.waitFor();
		const shown = await section.locator("dl > div").evaluateAll((rows) => rows.map((row) => `${row.querySelector("dt")?.textContent?.trim()}: ${row.querySelector("dd")?.textContent?.trim()}`));
		if (JSON.stringify(shown) !== JSON.stringify(step.facts)) throw new Error(`Review shows ${JSON.stringify(shown)}`);
		await section.getByText(step.note, { exact: true }).waitFor();
	},
	async expectArgoResourceAction(page, step) {
		await resourceActions(page).getByRole("button", { name: `Review ${step.name}`, exact: true, disabled: !step.enabled }).waitFor();
	},
	async reviewArgoResourceAction(page, step) {
		const action = resourceActions(page).getByRole("group", { name: step.name, exact: true });
		await action.getByRole("textbox", { name: step.parameter, exact: true }).fill(step.value);
		await action.getByRole("button", { name: `Review ${step.name}`, exact: true }).click();
	},
	async expectArgoResourceActionsText(page, step) {
		await resourceActions(page).getByText(step.text, { exact: true }).waitFor();
	},
	async expectRecovery(page, step) {
		const section = recovery(page);
		// "Superseded" is also the state of a stage. The verdict comes first.
		await section.getByText(step.verdict, { exact: true }).first().waitFor();
		await section.getByText(step.summary, { exact: true }).first().waitFor();
		const stages = await section.getByRole("listitem").evaluateAll((items) => items.map((item) => item.getAttribute("aria-label")));
		if (JSON.stringify(stages) !== JSON.stringify(step.stages)) throw new Error(`Recovery shows ${JSON.stringify(stages)}`);
		if (step.note !== undefined) await section.getByText(step.note, { exact: true }).waitFor();
	},
	async expectRecoveryOperation(page, step) {
		await recovery(page).getByText(new RegExp(`^After ${escapeRegExp(step.operation)}, \\d{4}-\\d{2}-\\d{2} \\d{2}:\\d{2}:\\d{2}( UTC)?$`)).waitFor();
	},
	async checkRecoveryAgain(page) {
		await recovery(page).getByRole("button", { name: "Check again", exact: true }).click();
	},
} satisfies Partial<WebActions>;
