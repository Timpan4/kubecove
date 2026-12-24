import type { Locator, Page } from "playwright-core";
import type { WebActions } from "./web-action";

const operations = (page: Page) => page.getByRole("region", { name: "Flux operations", exact: true });
const operation = (page: Page, label: string) => operations(page).getByRole("group", { name: label, exact: true });
const review = (page: Page) => page.getByRole("dialog", { name: /^Review / });

function expectSame(what: string, shown: string[], expected: string[]) {
	if (JSON.stringify(shown) !== JSON.stringify(expected)) throw new Error(`${what} shows ${JSON.stringify(shown)}`);
}

/** Shows without scrolling and with nothing on top of it. */
async function expectInView(message: Locator) {
	await message.waitFor();
	const shown = await message.evaluate((element) => {
		const { left, width, top, bottom } = element.getBoundingClientRect();
		return [top + 1, bottom - 1].every((y) => element.contains(document.elementFromPoint(left + width / 2, y)));
	});
	if (!shown) throw new Error(`${await message.textContent()} is out of view`);
}

export const fluxOperationsActions = {
	async configureFluxOperations(page, step) {
		await page.evaluate(`import('/src/lib/tauri-dev-mock-flux-operations.ts').then(m => m.configureFluxOperations(${JSON.stringify(step.state)}))`);
	},
	async expectFluxSubmissions(page, step) {
		const sent = await page.evaluate("import('/src/lib/tauri-dev-mock-flux-operations.ts').then(m => m.fluxOperationSubmissions())");
		if (sent !== step.count) throw new Error(`Kubernetes received ${String(sent)} Flux requests, expected ${step.count}`);
	},
	async expectFluxOperations(page, step) {
		await operations(page).getByText(step.status, { exact: true }).waitFor();
		const rows = operations(page).getByRole("group");
		await rows.nth(step.labels.length - 1).waitFor();
		expectSame("Flux operations", await rows.evaluateAll((items) => items.map((item) => item.getAttribute("aria-label") ?? "")), step.labels);
	},
	async expectFluxOperation(page, step) {
		const row = operation(page, step.label);
		await row.getByRole("button", { name: `Review ${step.label}`, exact: true, disabled: !step.enabled }).waitFor();
		if (step.reason) await row.getByText(step.reason, { exact: true }).waitFor();
	},
	async expectFluxUnsupported(page, step) {
		await operations(page).getByText(step.text, { exact: true }).waitFor();
		if (await operations(page).getByRole("group").count()) throw new Error("An unsupported Flux object offers operations");
	},
	async reviewFluxOperation(page, step) {
		await operation(page, step.label).getByRole("button", { name: `Review ${step.label}`, exact: true }).click();
	},
	async expectFluxReview(page, step) {
		const dialog = page.getByRole("dialog", { name: step.title, exact: true });
		await dialog.getByText(step.effect, { exact: true }).waitFor();
		await dialog.getByText(`Context: ${step.context}`, { exact: true }).waitFor();
	},
	async expectFluxReviewSection(page, step) {
		const section = review(page).getByRole("group", { name: step.section, exact: true });
		await section.waitFor();
		const lines = await section.locator("li, dl > div").evaluateAll((items) => items.map((item) => {
			const label = item.querySelector("dt")?.textContent?.trim();
			const value = (item.querySelector("dd") ?? item).textContent?.trim() ?? "";
			return label ? `${label}: ${value}` : value;
		}));
		expectSame(step.section, lines, step.lines);
		const focused = review(page).locator(":focus");
		if (await focused.count()) await expectInView(focused);
	},
	async expectFluxReviewError(page, step) {
		await expectInView(review(page).getByRole("alert").getByText(step.text, { exact: true }));
	},
	async expectFluxReviewUnobserved(page, step) {
		await expectInView(review(page).getByRole("status").getByText(step.text, { exact: true }));
	},
	async submitFluxReview(page, step) {
		// Escape before the answer must not hide a refusal, so every submit presses it at once.
		await review(page).getByRole("button", { name: step.label, exact: true }).evaluate(async (button: HTMLElement) => {
			button.click();
			await Promise.resolve();
			document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
		});
	},
	async cancelFluxReview(page) {
		await review(page).getByRole("button", { name: "Cancel", exact: true }).click();
		await review(page).waitFor({ state: "detached" });
	},
	async reviewFluxAgain(page) {
		await review(page).getByRole("button", { name: "Review again", exact: true }).click();
	},
	async openFluxReviewSource(page, step) {
		await review(page).getByRole("button", { name: `Open ${step.object}`, exact: true }).click();
	},
	async expectFluxSubmission(page, step) {
		await review(page).waitFor({ state: "detached" });
		const answer = operations(page).getByRole("status");
		await answer.getByText(step.title, { exact: true }).waitFor();
		await answer.getByText(step.message, { exact: true }).waitFor();
		if (step.unobserved) await answer.getByText(step.unobserved, { exact: true }).waitFor();
		if (step.waiting !== undefined) await answer.getByText("Waiting to see whether Kubernetes stored the request.", { exact: true }).waitFor({ state: step.waiting ? "visible" : "detached" });
	},
} satisfies Partial<WebActions>;
