import type { Locator, Page } from "playwright-core";
import type { WebActions } from "./web-action";
import { escapeRegExp } from "./web-locators";
import { openPage } from "./web-shell";

const coverage = (page: Page) => page.getByRole("region", { name: "Delivery list coverage", exact: true });

function row(page: Page, step: { context: string; kind: string; namespace: string; name: string }) {
	return page.getByRole("button", { name: new RegExp(`^${escapeRegExp(`Open ${step.kind} ${step.name} in ${step.namespace} on ${step.context}`)} · `) });
}

/** The list mounts only the rows near the viewport, so scroll from the top until the target is mounted. */
async function seek(page: Page, target: Locator) {
	await coverage(page).scrollIntoViewIfNeeded();
	for (let step = 0; step < 60; step += 1) {
		// A row can remount while the list measures itself, so a detached one is looked for again.
		if (await target.count() && await target.scrollIntoViewIfNeeded({ timeout: 1000 }).then(() => true, () => false)) return;
		await coverage(page).evaluate((node) => {
			let scroller = node.parentElement;
			while (scroller && !(scroller.scrollHeight > scroller.clientHeight && /(auto|scroll)/.test(getComputedStyle(scroller).overflowY))) scroller = scroller.parentElement;
			scroller?.scrollBy(0, scroller.clientHeight / 2);
		});
		await page.waitForTimeout(30);
	}
	throw new Error("The delivery list has no such entry");
}

export const deliveryListActions = {
	async openDeliveries(page, step) {
		if (step.from === "page") await page.getByRole("button", { name: "All deliveries", exact: true }).click();
		else await openPage(page, "All deliveries");
		await page.getByRole("heading", { name: "All deliveries", exact: true, level: 2 }).waitFor();
	},
	async leaveDeliveries(page) {
		await page.getByRole("button", { name: /^GitOps in / }).click();
		await page.getByRole("heading", { name: "GitOps", exact: true, level: 2 }).waitFor();
	},
	async expectDeliveryHeadline(page, step) {
		await coverage(page).getByText(step.text, { exact: true }).waitFor();
	},
	async expectDeliveryTotals(page, step) {
		await page.getByText(step.text, { exact: true }).waitFor();
	},
	async expectDeliveryCut(page, step) {
		await page.getByText(step.text, { exact: true }).waitFor();
	},
	async expectDeliveryCoverage(page, step) {
		const item = coverage(page).getByRole("listitem", { name: `Coverage of ${step.context}`, exact: true });
		await item.getByText(step.summary, { exact: true }).waitFor();
		const gaps = await item.locator("p").allInnerTexts();
		if (JSON.stringify(gaps) !== JSON.stringify(step.gaps)) throw new Error(`${step.context} has gaps ${JSON.stringify(gaps)}`);
	},
	async groupDeliveries(page, step) {
		await page.getByRole("button", { name: step.by, exact: true }).or(page.getByRole("radio", { name: step.by, exact: true })).click();
	},
	async expectDeliveryGroup(page, step) {
		const heading = page.getByRole("heading", { level: 3, name: `${step.label} ${step.count}`, exact: true });
		await seek(page, heading);
	},
	async expectDeliveryRow(page, step) {
		await seek(page, row(page, step));
		const parts = (await row(page, step).getAttribute("aria-label"))?.split(" · ") ?? [];
		for (const fact of [`UID ${step.uid}`, ...step.facts]) if (!parts.includes(fact)) throw new Error(`${step.name} on ${step.context} lacks ${fact}: ${parts.join(" · ")}`);
	},
	async openDeliveryRow(page, step) {
		await seek(page, row(page, step));
		await row(page, step).click();
	},
	async refreshDeliveries(page, step) {
		await page.evaluate(`import('/src/lib/tauri-dev-mock-delivery-list.ts').then(m => m.configureDeliveryList(${JSON.stringify(step.mode)}))`);
		await page.getByRole("button", { name: "Refresh deliveries", exact: true }).click();
	},
} satisfies Partial<WebActions>;
