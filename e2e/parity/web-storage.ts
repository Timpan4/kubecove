import type { Page } from "playwright-core";
import type { WebActions } from "./web-action";

const diagnosis = (page: Page) => page.getByRole("region", { name: "Storage diagnosis", exact: true });
const refresh = (page: Page) => page.getByRole("button", { name: "Refresh storage diagnosis", exact: true });

export const storageActions = {
	async expectStorageClaim(page, step) {
		await diagnosis(page).getByRole("article", { name: `Claim ${step.claim}`, exact: true }).getByText(step.binding, { exact: true }).waitFor();
	},
	async expectStorageFinding(page, step) {
		const finding = diagnosis(page).locator("[data-storage-finding]").filter({ has: page.getByText(step.title, { exact: true }) });
		await finding.getByText(step.text).waitFor();
	},
	async expectNoStorageFinding(page) {
		await diagnosis(page).getByRole("article").first().waitFor();
		if (await diagnosis(page).locator("[data-storage-finding]").count()) throw new Error("The diagnosis reports a finding");
	},
	async expectStorageRow(page, step) {
		const row = diagnosis(page).getByRole("group", { name: step.group, exact: true }).locator("dl > div")
			.filter({ has: page.locator("dt").getByText(step.label, { exact: true }) });
		await row.locator("dd").getByText(step.value, { exact: true }).waitFor();
	},
	async openStorageObject(page, step) {
		await diagnosis(page).getByRole("button", { name: `Open ${step.kind}/${step.name}`, exact: true }).first().click();
	},
	async expectClusterStorageDetail(page, step) {
		const header = page.getByRole("button", { name: "Close resource details", exact: true }).locator("xpath=ancestor::header");
		await header.getByRole("heading", { name: step.name, exact: true }).waitFor();
		await header.getByText(`${step.kind} / cluster`, { exact: true }).waitFor();
	},
	async refreshStorage(page) {
		await refresh(page).click();
	},
	async expectStorageError(page, step) {
		await diagnosis(page).getByRole("status").getByText(step.text, { exact: true }).waitFor();
	},
	async expectNoStorageDiagnosis(page) {
		// The metadata section renders after the details read, so its presence means the panel is loaded.
		await page.getByText("Advanced metadata", { exact: true }).waitFor();
		if (await diagnosis(page).count()) throw new Error("A Pod without claims shows a storage diagnosis");
	},
} satisfies Partial<WebActions>;
