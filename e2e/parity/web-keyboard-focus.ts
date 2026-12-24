import type { Page } from "playwright-core";
import type { FocusControl } from "./contract-keyboard-focus";
import type { WebActions } from "./web-action";
import { tabTo } from "./web-keyboard";

const control = (page: Page, name: FocusControl) => page.getByRole("button", { name: new RegExp(`^${name}\\b`) }).first();
const popover = (page: Page) => page.locator("[data-slot=popover-content]");

export const keyboardFocusActions = {
	async tabToControl(page, step) {
		await tabTo(page, control(page, step.control));
	},
	async pressFocusedControl(page, step) {
		await page.keyboard.press(step.key);
	},
	async tabInsidePopover(page, step) {
		await popover(page).waitFor();
		for (let press = 1; press <= step.presses; press++) {
			await page.keyboard.press("Tab");
			const inside = await popover(page).evaluate((node) => node.contains(document.activeElement));
			if (!inside) throw new Error(`Tab ${press} left the popover`);
		}
	},
	async escapePopover(page, step) {
		await page.keyboard.press("Escape");
		await popover(page).waitFor({ state: "hidden" });
		const trigger = await control(page, step.control).elementHandle();
		await page.waitForFunction((node) => node === document.activeElement, trigger);
	},
} satisfies Partial<WebActions>;
