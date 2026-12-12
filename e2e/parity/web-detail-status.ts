import type { WebActions } from "./web-action";

export const detailStatusActions = {
	async toggleDetailDisclosure(page, step) {
		const control = page.getByText(step.label, { exact: true }).first();
		if (step.key) await control.press(step.key);
		else await control.click();
	},
	async expectCachedPodDetails(page) {
		await page.getByText("Could not refresh details. Showing the last successful read.", { exact: true }).waitFor();
		await page.getByText("Identity", { exact: true }).first().waitFor();
	},
	async expectRawPodStatus(page, step) {
		const summary = page.locator("summary", { hasText: "Raw Pod status" });
		await summary.waitFor({ state: "visible" });
		const disclosure = page.locator(step.open ? "details[open]" : "details:not([open])").filter({ has: summary });
		await disclosure.waitFor({ state: "visible" });
		const status = disclosure.locator("pre");
		await status.waitFor({ state: step.open ? "visible" : "hidden" });
		if (!step.open) return;
		const payload = await status.textContent();
		for (const text of step.contains) {
			if (!payload?.includes(text)) throw new Error(`Missing Pod status diagnostic ${text}`);
		}
	},
	// Closed `<details>` keep their children in the DOM, so hidden is the web equivalent of absent.
	// Every match must be hidden, as the native driver rejects any visible one.
	async expectNoPageText(page, step) {
		await page.getByText(step.text, { exact: true }).or(page.getByRole("button", { name: step.text, exact: true })).filter({ visible: true }).first().waitFor({ state: "detached" });
	},
} satisfies Partial<WebActions>;
