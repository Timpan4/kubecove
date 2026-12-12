import type { WebActions } from "./web-action";

export const detailStatusActions = {
	async toggleDetailDisclosure(page, step) {
		await page.getByText(step.label, { exact: true }).first().click();
	},
	async expectRawPodStatus(page, step) {
		const status = page.locator("details").filter({ has: page.locator("summary", { hasText: "Raw Pod status" }) }).locator("pre");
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
		await page.getByText(step.text, { exact: true }).filter({ visible: true }).first().waitFor({ state: "detached" });
	},
} satisfies Partial<WebActions>;
