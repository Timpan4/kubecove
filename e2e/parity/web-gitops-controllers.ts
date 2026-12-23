import type { Page } from "playwright-core";
import type { WebActions } from "./web-action";
import { escapeRegExp } from "./web-locators";

function panel(page: Page, provider: string) {
	return page.getByRole("region", { name: `${provider} controller health`, exact: true });
}

function row(page: Page, step: { kind: string; name: string; namespace: string }) {
	return page.getByRole("button", { name: new RegExp(`^${escapeRegExp(`Open ${step.kind} ${step.name} in ${step.namespace}`)} · `) });
}

export const gitOpsControllersActions = {
	async configureGitOpsControllers(page, step) {
		await page.evaluate(`import('/src/lib/tauri-dev-mock-gitops-controllers.ts').then(m => m.configureGitOpsControllers(${JSON.stringify(step.mode)}))`);
		await page.getByRole("button", { name: "Live updates and refresh options", exact: true }).first().click();
		await page.getByRole("button", { name: "Refresh (clear cache)", exact: true }).click();
		await page.keyboard.press("Escape");
	},
	async expectGitOpsControllers(page, step) {
		await panel(page, step.provider).getByText(step.status, { exact: true }).waitFor();
		if (step.detail) await panel(page, step.provider).getByText(step.detail, { exact: true }).waitFor();
		else if (await panel(page, step.provider).locator("p").count()) throw new Error(`${step.provider} explains a complete ready count`);
	},
	async toggleGitOpsControllers(page, step) {
		const toggle = (verb: string, expanded: boolean) => panel(page, step.provider).getByRole("button", { name: `${verb} details for ${step.provider} controllers`, exact: true, expanded });
		await toggle(step.expanded ? "Show" : "Hide", !step.expanded).click();
		await toggle(step.expanded ? "Hide" : "Show", step.expanded).waitFor();
	},
	async expectGitOpsController(page, step) {
		const label = await row(page, step).getAttribute("aria-label");
		for (const fact of step.facts) if (!label?.split(" · ").includes(fact)) throw new Error(`${step.name} lacks ${fact}: ${label}`);
	},
	// A preceding step waits for the panel's rows.
	async expectNoGitOpsController(page, step) {
		if (await row(page, step).count()) throw new Error(`${step.name} is listed`);
	},
	async openGitOpsController(page, step) {
		await row(page, step).click();
	},
} satisfies Partial<WebActions>;
