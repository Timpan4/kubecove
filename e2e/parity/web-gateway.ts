import type { Page } from "playwright-core";
import type { WebActions } from "./web-action";

const panel = (page: Page) => page.getByRole("region", { name: "Gateway API evidence", exact: true });
/** Text beside the cards. A card holds what is specific to one object, so its text does not count. */
const outsideCards = (page: Page, text: string) =>
	panel(page).getByText(text, { exact: true }).and(panel(page).locator(':not([role="group"], [role="group"] *)'));
const card = (page: Page, name: string) => panel(page).getByRole("group", { name, exact: true });

export const gatewayActions = {
	async expectGatewayCard(page, step) {
		for (const text of step.texts) await card(page, step.card).getByText(text, { exact: true }).first().waitFor();
	},
	async expectGatewayText(page, step) {
		await outsideCards(page, step.text).waitFor();
	},
	async expectNoGatewayText(page, step) {
		await panel(page).getByText(step.text, { exact: true }).waitFor({ state: "detached" });
	},
	async openGatewayTarget(page, step) {
		await card(page, step.card).getByRole("button", { name: `Open ${step.target}`, exact: true }).click();
	},
	async expectGatewayOpenError(page, step) {
		const error = card(page, step.card).getByText(step.text, { exact: true });
		await error.waitFor();
		const inView = await error.evaluate((element) => {
			const { left, width, top, bottom } = element.getBoundingClientRect();
			return [top + 1, bottom - 1].every((y) => element.contains(document.elementFromPoint(left + width / 2, y)));
		});
		if (!inView) throw new Error(`${step.text} is outside the viewport`);
	},
	async expectRouteOutcome(page, step) {
		await page.getByRole("region", { name: "Configured path", exact: true })
			.getByRole("group", { name: step.route, exact: true })
			.getByText(step.text, { exact: true }).waitFor();
	},
	async refreshGateway(page) {
		await panel(page).getByRole("button", { name: "Refresh evidence", exact: true }).click();
	},
} satisfies Partial<WebActions>;
