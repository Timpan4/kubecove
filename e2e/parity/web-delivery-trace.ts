import type { Page } from "playwright-core";
import type { WebActions } from "./web-action";
import { clipboardRecorder } from "./web-feedback";

const delivery = (page: Page) => page.getByRole("region", { name: "Delivery", exact: true });

const pointer = (page: Page) => page.getByRole("region", { name: "Delivery status", exact: true });

/** The instant behind "Next eligible 2026-06-29 20:00 UTC+02:00", in whatever zone the client shows. */
function eligibleInstant(text: string): string {
	const match = /^Next eligible (\d{4}-\d{2}-\d{2}) (\d{2}:\d{2}) UTC([+-]\d{2}:\d{2})?$/.exec(text.trim());
	if (!match) throw new Error(`The next eligible time does not name its zone: ${text}`);
	return new Date(`${match[1]}T${match[2]}:00${match[3] ?? "Z"}`).toISOString();
}

export const deliveryTraceActions = {
	async expectDelivery(page, step) {
		const section = delivery(page);
		await section.getByText(step.summary, { exact: true }).waitFor();
		// The section's own state leads it, before any controller's state.
		const header = section.locator("div").first();
		await header.getByText(step.state, { exact: true }).waitFor();
	},
	async expectDeliveryBlocker(page, step) {
		const blocker = delivery(page).getByRole("group", { name: step.title, exact: true });
		await blocker.getByText(step.message, { exact: true }).waitFor();
		await blocker.getByText(step.evidence, { exact: true }).waitFor();
		const inspect = blocker.getByRole("button", { name: `Inspect ${step.inspect}`, exact: true });
		if (await inspect.count() !== 1) throw new Error(`The blocker does not offer ${step.inspect}`);
		const eligible = blocker.getByText(/^Next eligible /);
		if (step.eligibleAt === undefined) {
			if (await eligible.count()) throw new Error("The blocker claims a next eligible time");
			return;
		}
		const shown = eligibleInstant(await eligible.innerText());
		if (shown !== new Date(step.eligibleAt).toISOString()) throw new Error(`Next eligible at ${shown}, expected ${step.eligibleAt}`);
	},
	async expectDeliveryIdleBlocker(page, step) {
		const blocker = delivery(page).getByRole("group", { name: step.title, exact: true });
		await blocker.getByText(step.message, { exact: true }).waitFor();
		await blocker.getByText("No change is known to wait for this.", { exact: true }).waitFor();
	},
	async inspectDeliveryBlocker(page, step) {
		await delivery(page).getByRole("button", { name: `Inspect ${step.inspect}`, exact: true }).click();
	},
	async expectDeliveryFact(page, step) {
		const section = delivery(page).getByRole("region", { name: step.section, exact: true });
		const row = section.locator("dl > div")
			.filter({ has: page.locator("dt").getByText(step.label, { exact: true }) })
			.filter({ has: page.locator("dd").getByText(step.value, { exact: true }) });
		await row.getByText(step.evidence, { exact: true }).waitFor();
	},
	async openDeliveryObject(page, step) {
		await delivery(page).getByRole("button", { name: `Open ${step.object}`, exact: true }).first().click();
	},
	async expectDeliveryNotOpenable(page, step) {
		const section = delivery(page);
		await section.getByText(step.object, { exact: true }).first().waitFor();
		for (const verb of ["Open", "Inspect"]) {
			if (await section.getByRole("button", { name: `${verb} ${step.object}`, exact: true }).count()) throw new Error(`${step.object} can be opened`);
		}
		// Whatever it is called, a control beside the name would lead to a local object.
		const value = section.locator("dl > div dd").filter({ has: page.getByText(step.object, { exact: true }) });
		if (!await value.count()) throw new Error(`No fact names ${step.object}`);
		if (await value.locator("a, button, [role=link], [role=button]").count()) throw new Error(`The fact that names ${step.object} has a control`);
	},
	async expectDeliveryGap(page, step) {
		const gaps = delivery(page).getByRole("group", { name: "Missing evidence", exact: true });
		await gaps.getByText(step.text, { exact: true }).waitFor();
	},
	async expectDeliveryFailure(page, step) {
		const section = delivery(page);
		await section.getByRole("alert").getByText(step.title, { exact: true }).waitFor();
		await section.getByRole("button", { name: "Retry delivery", exact: true }).waitFor();
		// A failed read must not read as an answer about ownership.
		if (await section.getByText(/No Argo CD or Flux claim/).count()) throw new Error("A failed read claims that nothing owns the object");
	},
	async retryDelivery(page) {
		await delivery(page).getByRole("button", { name: "Retry delivery", exact: true }).click();
	},
	async expectDeliveryFits(page) {
		const clipped = await delivery(page).evaluate((section) => {
			let scroller = section.parentElement;
			while (scroller && !/auto|scroll/.test(getComputedStyle(scroller).overflowY)) scroller = scroller.parentElement;
			if (!scroller) return ["The detail panel does not scroll"];
			// The width the panel shows without its border and scrollbar.
			const left = scroller.getBoundingClientRect().left + scroller.clientLeft;
			const { left: start, right: end } = section.getBoundingClientRect();
			if (start < left - 0.5 || end > left + scroller.clientWidth + 0.5) return ["The section is wider than the detail panel"];
			const limit = end + 0.5;
			return [section, ...section.querySelectorAll<HTMLElement>("p, h4, dt, dd, span, button")]
				.filter((element) => element.getBoundingClientRect().right > limit || (getComputedStyle(element).display !== "inline" && element.scrollWidth > element.clientWidth + 1))
				.map((element) => element.textContent?.trim().slice(0, 80));
		});
		if (clipped.length) throw new Error(`Delivery text does not fit: ${clipped.join(" | ")}`);
	},
	async expectDeliveryCopy(page, step) {
		await page.evaluate(clipboardRecorder);
		await page.evaluate(() => { delete document.documentElement.dataset.copyValue; });
		await delivery(page).getByRole("button", { name: `Copy ${step.label}: ${step.value}`, exact: true }).first().click();
		await page.waitForFunction(() => document.documentElement.dataset.copyValue !== undefined);
		const copied = await page.evaluate(() => document.documentElement.dataset.copyValue);
		if (copied !== step.value) throw new Error(`Copied ${JSON.stringify(copied)}, expected ${JSON.stringify(step.value)}`);
	},
	async expectDeliveryDescribes(page, step) {
		await delivery(page).or(pointer(page)).getByText(`This describes the object you opened, UID ${step.uid}, not the one that now has its name.`, { exact: true }).waitFor();
	},
	async expectDeliveryPointer(page, step) {
		const card = pointer(page);
		await card.getByText(step.state, { exact: true }).waitFor();
		const title = await card.locator("p").first().innerText();
		if (title.split(" · Next eligible ")[0] !== step.title) throw new Error(`The pointer says ${title}`);
		await card.getByText(step.message, { exact: true }).waitFor();
		const inspect = await card.getByRole("button", { name: /^Inspect / }).allInnerTexts();
		const expected = step.inspect === undefined ? [] : [`Inspect ${step.inspect}`];
		if (inspect.join() !== expected.join()) throw new Error(`The pointer offers ${inspect.join() || "no object"}`);
		// The pointer never repeats the section.
		if (await delivery(page).count()) throw new Error("The Argo CD tab shows the whole Delivery section");
	},
	async inspectDeliveryPointer(page) {
		await pointer(page).getByRole("button", { name: /^Inspect / }).click();
	},
	async showDelivery(page) {
		await pointer(page).getByRole("button", { name: "Show delivery", exact: true }).click();
	},
	async expectReplacedNotice(page, step) {
		await page.getByText(`A different object now has this name. Opened UID ${step.opened}, live UID ${step.live}.`, { exact: true }).waitFor();
	},
} satisfies Partial<WebActions>;
