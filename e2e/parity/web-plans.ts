import type { Locator, Page } from "playwright-core";
import type { WebActions } from "./web-action";
import { resourceRow } from "./web-resource-table";

const dialog = (page: Page) => page.getByRole("dialog");
const bar = (page: Page) => page.getByRole("group", { name: "Bulk actions", exact: true });
const drain = (page: Page) => page.getByRole("region", { name: "Node drain", exact: true });
const notice = (page: Page) => page.getByRole("status", { name: "Plan run", exact: true });
const checkbox = (page: Page, step: { kind: string; name: string; namespace: string }) =>
	resourceRow(page, step).getByRole("checkbox", { name: `Select ${step.kind} ${step.name}`, exact: true });
const reviewed = (page: Page, object: string) => dialog(page).getByRole("list", { name: "Plan objects", exact: true }).getByRole("listitem", { name: object, exact: true });
const result = (page: Page, object: string) => dialog(page).getByRole("list", { name: "Plan results", exact: true }).getByRole("listitem", { name: object, exact: true });

/** Reads again until the lines match, because a run goes on while it is read. */
async function expectLines(what: string, read: () => Promise<string[]>, expected: string[]) {
	const deadline = Date.now() + 15_000;
	let lines: string[] = [];
	do {
		lines = await read();
		if (JSON.stringify(lines) === JSON.stringify(expected)) return;
		await new Promise((resolve) => setTimeout(resolve, 50));
	} while (Date.now() < deadline);
	throw new Error(`${what} shows ${JSON.stringify(lines)}`);
}

const objectLines = (list: Locator) => list.locator(":scope > li").evaluateAll((items) => items.map((item) =>
	`${item.querySelector("[data-plan-item-title]")?.textContent?.trim()}: ${item.querySelector("[data-slot=badge]")?.textContent?.trim()}`));

export const plansActions = {
	async configurePlans(page, step) {
		await page.evaluate(`import('/src/lib/tauri-dev-mock-plans.ts').then(m => m.configurePlans(${JSON.stringify(step.state)}))`);
	},
	async expectPlanStarts(page, step) {
		const starts = await page.evaluate("import('/src/lib/tauri-dev-mock-plans.ts').then(m => m.planStarts())");
		if (starts !== step.count) throw new Error(`The backend started ${String(starts)} Plans, expected ${step.count}`);
	},

	async toggleRowSelection(page, step) {
		const box = checkbox(page, step);
		if (step.key) await box.press(step.range ? `Shift+${step.key}` : step.key);
		else await box.click(step.range ? { modifiers: ["Shift"] } : {});
	},
	async extendRowSelection(page, step) {
		await page.keyboard.press(`Shift+${step.key}`);
	},
	async toggleShownRows(page) {
		await page.getByRole("checkbox", { name: "Select all rows on this page", exact: true }).click();
	},
	async selectMatchingRows(page, step) {
		await bar(page).getByRole("button", { name: `Select all ${step.count} matching`, exact: true }).click();
	},
	async clearRowSelection(page) {
		await bar(page).getByRole("button", { name: "Clear", exact: true }).click();
	},
	async expectRowSelection(page, step) {
		if (step.text) await bar(page).getByText(step.text, { exact: true }).waitFor();
		else await bar(page).waitFor({ state: "detached" });
	},
	async expectRowSelected(page, step) {
		await resourceRow(page, step).getByRole("checkbox", { name: `Select ${step.kind} ${step.name}`, exact: true, checked: step.selected }).waitFor();
	},
	async expectRowNotSelectable(page, step) {
		await checkbox(page, step).waitFor();
		if (await checkbox(page, step).isEnabled()) throw new Error(`${step.kind} ${step.name} can be selected`);
	},
	async expectBulkActions(page, step) {
		if (step.reason) await bar(page).getByText(step.reason, { exact: true }).waitFor();
		const known = ["Restart", "Pause rollout", "Resume rollout", "Delete"];
		await expectLines("The bulk bar", async () => (await bar(page).getByRole("button").allTextContents()).map((text) => text.trim()).filter((text) => known.includes(text)), step.labels);
	},
	async reviewBulkAction(page, step) {
		await bar(page).getByRole("button", { name: step.label, exact: true }).click();
	},

	async openNode(page, step) {
		await page.getByRole("button", { name: `Open resource ${step.name}`, exact: true }).click();
		await page.getByRole("button", { name: "Close resource details" }).waitFor();
	},
	async setDrainOption(page, step) {
		const box = drain(page).getByRole("checkbox", { name: step.label, exact: true });
		if ((await box.getAttribute("aria-checked") === "true") !== step.checked) await box.click();
	},
	async setDrainSeconds(page, step) {
		await drain(page).getByRole("textbox", { name: step.label, exact: true }).fill(step.value);
	},
	async expectDrainError(page, step) {
		await drain(page).getByRole("alert").getByText(step.text, { exact: true }).waitFor();
	},
	async reviewNodeDrain(page) {
		await drain(page).getByRole("button", { name: "Review drain", exact: true }).click();
	},

	async expectPlanReview(page, step) {
		const review = page.getByRole("dialog", { name: step.title, exact: true });
		const scope = review.locator("[data-plan-scope]");
		await scope.getByText(step.context, { exact: true }).waitFor();
		await scope.getByText(step.summary, { exact: true }).waitFor();
		if (step.confirm) await review.getByRole("button", { name: step.confirm, exact: true }).waitFor();
		if (step.blocked) {
			await review.getByRole("status").getByText(step.blocked, { exact: true }).waitFor();
			await expectLines("The blocked review", async () => (await review.locator("[data-slot=button]").allTextContents()).map((text) => text.trim()).filter((text) => text !== "Changes"), ["Cancel", "Review again"]);
		}
	},
	async expectPlanObjects(page, step) {
		await expectLines("The review", () => objectLines(dialog(page).getByRole("list", { name: "Plan objects", exact: true })), step.objects);
	},
	async expectPlanNotes(page, step) {
		await expectLines(step.object, async () => (await reviewed(page, step.object).locator("[data-plan-item-notes] > li").allTextContents()).map((text) => text.trim()), step.notes);
	},
	async expectPlanDiff(page, step) {
		const toggle = dialog(page).getByRole("button", { name: `Changes of ${step.object}`, exact: true });
		if (await toggle.getAttribute("aria-expanded") !== "true") await toggle.click();
		const text = await dialog(page).getByLabel(`Diff of ${step.object}`, { exact: true }).textContent() ?? "";
		const changed = text.split("\n").filter((line) => /^[+-](?![+-]{2})/.test(line)).map((line) => `${line.charAt(0)} ${line.slice(1).trim()}`);
		if (JSON.stringify(changed) !== JSON.stringify(step.lines)) throw new Error(`${step.object} changes ${JSON.stringify(changed)}`);
	},
	async setPlanFailurePolicy(page, step) {
		await dialog(page).getByRole("group", { name: "If an object fails", exact: true }).getByRole("button", { name: step.policy, exact: true }).click();
	},
	async expectPlanFailurePolicy(page, step) {
		await dialog(page).getByRole("group", { name: "If an object fails", exact: true }).getByRole("button", { name: step.policy, exact: true, pressed: true }).waitFor();
	},
	async confirmPlan(page, step) {
		await dialog(page).getByRole("button", { name: step.label, exact: true }).evaluate((button: HTMLElement) => {
			button.click();
			button.click();
		});
	},
	async expectPlanError(page, step) {
		await dialog(page).getByRole("alert").getByText(step.text, { exact: true }).waitFor();
	},
	async closePlan(page) {
		await dialog(page).getByRole("button", { name: /^(Cancel|Hide|Close)$/ }).click();
		await dialog(page).waitFor({ state: "detached" });
	},

	async expectPlanRun(page, step) {
		const run = page.getByRole("dialog", { name: step.title, exact: true }).locator("[data-plan-run]").getByRole("status");
		await run.getByText(step.state, { exact: true }).waitFor();
		await run.getByText(step.summary, { exact: true }).waitFor();
	},
	async expectPlanResults(page, step) {
		await expectLines("The run", () => objectLines(dialog(page).getByRole("list", { name: "Plan results", exact: true })), step.objects);
	},
	async expectPlanMessage(page, step) {
		await result(page, step.object).getByText(step.text, { exact: true }).waitFor();
	},
	async expectPlanAdvice(page, step) {
		const advice = dialog(page).getByText(step.text, { exact: true });
		await advice.waitFor();
		if (step.text.includes("emptyDir")) {
			const visible = await advice.evaluate((element) => {
				const box = element.getBoundingClientRect();
				return element.contains(document.elementFromPoint(box.x + box.width / 2, box.y + box.height / 2));
			});
			if (!visible) throw new Error("The data loss warning is outside the visible review");
		}
	},
	async stopPlan(page) {
		await dialog(page).getByRole("button", { name: "Stop after this object", exact: true }).click();
	},
	async expectPlanNotice(page, step) {
		await notice(page).getByText(step.name, { exact: true }).waitFor();
		await notice(page).getByText(step.state, { exact: true }).waitFor();
	},
	async openPlanRun(page) {
		await notice(page).getByRole("button", { name: "Show run", exact: true }).click();
	},
} satisfies Partial<WebActions>;
