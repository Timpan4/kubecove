import type { Page } from "playwright-core";
import type { WebActions } from "./web-action";

const consumers = (page: Page) => page.getByRole("region", { name: /^(Used by|Sources also used by)$/ });
const inContext = (page: Page, context: string) => consumers(page).getByRole("region", { name: `Consumers in ${context}`, exact: true });

export const sourceConsumersActions = {
	async findConsumers(page) {
		await consumers(page).getByRole("button", { name: "Find consumers", exact: true }).click();
	},
	async expectConsumers(page, step) {
		await consumers(page).getByText(step.summary, { exact: true }).waitFor();
		if (step.origin) await consumers(page).getByText(step.origin, { exact: true }).waitFor();
	},
	async expectConsumer(page, step) {
		const row = inContext(page, step.context).getByRole("listitem", { name: step.object, exact: true });
		await row.getByText(step.state, { exact: true }).waitFor();
		await row.locator("span").getByText(step.basis, { exact: true }).waitFor();
		await row.getByText(step.line, { exact: true }).waitFor();
	},
	async expectConsumersGap(page, step) {
		await consumers(page).getByRole("group", { name: "Missing coverage", exact: true }).getByText(step.text, { exact: true }).waitFor();
		await consumers(page).getByText("Incomplete", { exact: true }).waitFor();
	},
	async expectConsumersNote(page, step) {
		await consumers(page).getByText(step.text, { exact: true }).waitFor();
	},
	async expectConsumersNotRuledOut(page) {
		if (await consumers(page).getByText(/no consumers/i).count()) throw new Error("An incomplete lookup claims there are no consumers");
	},
	async expectConsumersFailure(page, step) {
		await consumers(page).getByRole("alert").getByText(step.title, { exact: true }).waitFor();
		await consumers(page).getByRole("button", { name: "Retry consumers", exact: true }).waitFor();
	},
	async retryConsumers(page) {
		await consumers(page).getByRole("button", { name: "Retry consumers", exact: true }).click();
	},
	async openConsumer(page, step) {
		await inContext(page, step.context).getByRole("button", { name: `Open ${step.object} in ${step.context}`, exact: true }).click();
	},
	async expectConsumersFit(page) {
		const clipped = await consumers(page).evaluate((section) => {
			const limit = section.getBoundingClientRect().right + 0.5;
			return [section, ...section.querySelectorAll<HTMLElement>("p, h4, li, span, button")]
				.filter((element) => element.getBoundingClientRect().right > limit || (getComputedStyle(element).display !== "inline" && element.scrollWidth > element.clientWidth + 1))
				.map((element) => element.textContent?.trim().slice(0, 80));
		});
		if (clipped.length) throw new Error(`Consumer text does not fit: ${clipped.join(" | ")}`);
	},
} satisfies Partial<WebActions>;
