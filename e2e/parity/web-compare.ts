import type { Page } from "playwright-core";
import type { WebActions } from "./web-action";

const button = (page: Page, name: string) => page.getByRole("button", { name, exact: true });
const card = (page: Page, title: string) => page.getByText(title, { exact: true }).locator("..");
const panel = (page: Page) => button(page, "Close comparison").locator("../..");

export const compareActions = {
	async openComparison(page) {
		await button(page, "Compare resources").click();
	},
	async chooseComparison(page, step) {
		const label = [step.context, step.namespace, step.name].join(" · ");
		const select = page.getByRole("combobox", { name: "Compare with", exact: true });
		await select.waitFor();
		const filter = page.getByLabel("Filter comparison resources");
		if (await filter.isVisible()) await filter.fill(label);
		await select.click();
		await page.getByRole("option", { name: label, exact: true }).click();
	},
	async runComparison(page) {
		await button(page, "Compare").click();
	},
	async refreshComparison(page) {
		await button(page, "Refresh comparison").click();
	},
	async expectComparisonChanged(page, step) {
		for (const [title, context] of [["This copy", step.focused], ["Selected copy", step.compared]] as const) {
			const side = card(page, title);
			await side.getByText(`${context} · apps/v1 ${step.kind}`, { exact: true }).waitFor();
			await side.getByText(`${step.namespace} / ${step.name}`, { exact: true }).waitFor();
			await side.getByText(/^UID \S+/).waitFor();
			await side.getByText(/^Read \S+/).waitFor();
		}
		const diff = panel(page).locator("pre");
		for (const [sign, replicas] of [["-", step.before], ["[+]", step.after]] as const) {
			await diff.locator("span").filter({ hasText: new RegExp(`^${sign}\\s*"?replicas"?:\\s*${replicas},?\\s*$`) }).waitFor();
		}
	},
	async expectComparisonCopies(page, step) {
		await card(page, "This copy").getByText(`payments / ${step.left}`, { exact: true }).waitFor();
		await card(page, "Selected copy").getByText(`payments / ${step.right}`, { exact: true }).waitFor();
		const diff = panel(page).locator("pre");
		await diff.getByText(`-  name: ${step.left}`, { exact: true }).waitFor();
		await diff.getByText(`+  name: ${step.right}`, { exact: true }).waitFor();
	},
	async expectComparisonHidden(page) {
		if (await button(page, "Compare resources").count()) throw new Error("Secret comparison available");
	},
	async expectComparisonUnavailable(page, step) {
		const selected = card(page, step.reason === "stale" ? "This copy" : "Selected copy");
		const reason = { denied: /Permission denied/, missing: /Not found/, stale: /Stale.*replaced/ }[step.reason];
		await selected.getByText(reason).waitFor();
		await selected.getByText(`${step.context} ·`).waitFor();
		await card(page, step.reason === "stale" ? "Selected copy" : "This copy").getByText(/^Read \S+/).waitFor();
		await panel(page).getByText("No diff. One or both copies are unavailable.", { exact: true }).waitFor();
		if (await panel(page).locator("pre").count()) throw new Error("Comparison retained a diff after denial");
	},
	async closeComparison(page) {
		await button(page, "Close comparison").click();
		await button(page, "Compare resources").waitFor();
	},
} satisfies Partial<WebActions>;
