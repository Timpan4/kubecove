import type { Page } from "playwright-core";
import type { WebActions } from "./web-action";

const comparison = (page: Page) => page.getByRole("region", { name: "Delivery comparison", exact: true });
const sideCard = (page: Page, step: { side: string; context: string }) =>
	comparison(page).getByRole("group", { name: `${step.side} · ${step.context}`, exact: true });

export const deliveryCompareActions = {
	async expectDeliveryComparison(page, step) {
		const statement = comparison(page).getByText(step.headline, { exact: true }).locator("..");
		await statement.waitFor();
		for (const line of step.lines) await statement.getByText(line, { exact: true }).waitFor();
	},
	async expectDeliverySide(page, step) {
		const card = sideCard(page, step);
		await card.waitFor();
		for (const text of step.texts) await card.getByText(text, { exact: true }).first().waitFor();
		if (step.state !== undefined) await card.locator("div").first().getByText(step.state, { exact: true }).waitFor();
	},
	async inspectDeliverySideBlocker(page, step) {
		await sideCard(page, step).getByRole("button", { name: `Inspect ${step.inspect}`, exact: true }).click();
	},
	async expectNoDeliveryComparison(page) {
		// A late reply would render in the frames after its release.
		await page.evaluate(() => new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve))));
		if (await comparison(page).count()) throw new Error("A delivery comparison is shown without a current Compare");
	},
	async expectDeliveryComparisonFits(page) {
		const clipped = await comparison(page).evaluate((section) => {
			const limit = section.getBoundingClientRect().right + 0.5;
			return [...section.querySelectorAll<HTMLElement>("p, span, button")]
				.filter((element) => element.getBoundingClientRect().right > limit || (getComputedStyle(element).display !== "inline" && element.scrollWidth > element.clientWidth + 1))
				.map((element) => element.textContent?.trim().slice(0, 80));
		});
		if (clipped.length) throw new Error(`Comparison text does not fit: ${clipped.join(" | ")}`);
	},
} satisfies Partial<WebActions>;
