import type { Page } from "playwright-core";
import type { WebActions } from "./web-action";

const files = (page: Page) => page.getByRole("tabpanel").getByRole("region", { name: "Container files", exact: true });
const review = (page: Page) => page.getByRole("dialog", { name: /^Review (download|upload) of / });
const transfer = (page: Page) => files(page).getByRole("region", { name: "Transfer", exact: true });
const MOCK = "/src/lib/tauri-dev-mock-container-files.ts";

function expectSame(what: string, shown: string[], expected: string[]) {
	if (JSON.stringify(shown) !== JSON.stringify(expected)) throw new Error(`${what} shows ${JSON.stringify(shown)}`);
}

/** Web driver actions. Reviewed container file transfer (ADR 0049). */
export const containerFilesActions = {
	async configureContainerFiles(page, step) {
		await page.evaluate(`import(${JSON.stringify(MOCK)}).then(m => m.configureContainerFiles(${JSON.stringify(step.state)}))`);
	},
	async expectContainerWrites(page, step) {
		const writes = await page.evaluate(`import(${JSON.stringify(MOCK)}).then(m => m.containerFileWrites())`);
		if (writes !== step.count) throw new Error(`The container received ${String(writes)} files, expected ${step.count}`);
	},
	async openContainerFiles(page) {
		const browse = files(page).getByRole("button", { name: "Browse files", exact: true });
		await browse.scrollIntoViewIfNeeded();
		if (await files(page).getByRole("table").count()) throw new Error("The container was read before the user asked for its files");
		await browse.click();
	},
	async openContainerPath(page, step) {
		const path = files(page).getByRole("textbox", { name: "Container path", exact: true });
		await path.fill(step.path);
		await path.press("Enter");
	},
	async openContainerDirectory(page, step) {
		await files(page).getByRole("table").getByRole("button", { name: step.name, exact: true }).click();
	},
	async expectContainerFiles(page, step) {
		await files(page).getByRole("combobox", { name: "File container", exact: true }).filter({ hasText: step.container }).waitFor();
		const table = files(page).getByRole("table", { name: `Files in ${step.path}`, exact: true });
		await table.waitFor();
		const rows = await table.locator("tbody tr:not([data-parent])").evaluateAll((items) => items.map((row) => [...row.children].slice(0, 2).map((cell) => cell.textContent?.trim()).join(": ")));
		expectSame(step.path, rows, step.entries);
		if (step.entries.length === 0) await files(page).getByText("This directory is empty", { exact: true }).waitFor();
	},
	async expectContainerFilesError(page, step) {
		const alert = files(page).getByRole("alert");
		await alert.getByText(step.title, { exact: true }).waitFor();
		await alert.getByText(step.text, { exact: true }).waitFor();
		if (await files(page).getByRole("table").count()) throw new Error("A failed read still shows files");
	},
	async expectContainerFileDownload(page, step) {
		await files(page).getByRole("rowheader", { name: step.name, exact: true }).waitFor();
		const shown = await files(page).getByRole("button", { name: `Download ${step.name}`, exact: true }).count() > 0;
		if (shown !== step.shown) throw new Error(`Download ${step.name} is ${shown ? "offered" : "missing"}`);
	},
	async reviewContainerDownload(page, step) {
		await files(page).getByRole("button", { name: `Download ${step.name}`, exact: true }).click();
	},
	async reviewContainerUpload(page, step) {
		const chooser = page.waitForEvent("filechooser");
		await files(page).getByRole("button", { name: "Upload file", exact: true }).click();
		await (await chooser).setFiles({ name: step.fileName, mimeType: "application/octet-stream", buffer: Buffer.from(step.content) });
	},
	async expectContainerTransferReview(page, step) {
		const dialog = page.getByRole("dialog", { name: step.title, exact: true });
		await dialog.getByText(step.effect, { exact: true }).waitFor();
		await dialog.getByText(`Context: ${step.context}`, { exact: true }).waitFor();
		expectSame("Warnings", await dialog.getByRole("list", { name: "Warnings", exact: true }).getByRole("listitem").allTextContents(), step.warnings);
		await dialog.getByRole("button", { name: /^(Download|Upload|Upload and replace)$/, disabled: !step.enabled }).waitFor();
	},
	async expectContainerTransferFact(page, step) {
		const facts = await review(page).locator("dl > div").evaluateAll((items) => items.map((item) => `${item.querySelector("dt")?.textContent?.trim()}: ${item.querySelector("dd")?.textContent?.trim()}`));
		if (!facts.includes(step.fact)) throw new Error(`The review shows ${JSON.stringify(facts)}`);
	},
	async allowContainerOverwrite(page) {
		await review(page).getByRole("checkbox", { name: "Replace the existing file", exact: true }).click();
	},
	async confirmContainerTransfer(page, step) {
		await review(page).getByRole("button", { name: step.label, exact: true }).click();
	},
	async closeContainerTransferReview(page) {
		await review(page).getByRole("button", { name: "Cancel", exact: true }).click();
		await review(page).waitFor({ state: "detached" });
	},
	async expectContainerTransferReviewError(page, step) {
		await review(page).getByRole("alert").getByText(step.text, { exact: true }).waitFor();
		if (await review(page).getByRole("button", { name: /^(Download|Upload)/ }).count()) throw new Error("A refused review can still be confirmed");
	},
	async expectContainerTransfer(page, step) {
		await review(page).waitFor({ state: "detached" });
		await transfer(page).getByRole("heading", { name: step.title, exact: true }).waitFor();
		await transfer(page).getByText(step.status, { exact: true }).waitFor();
		if (step.detail) await transfer(page).getByText(step.detail, { exact: true }).waitFor();
	},
	async cancelContainerTransfer(page) {
		await transfer(page).getByRole("button", { name: "Cancel transfer", exact: true }).click();
	},
} satisfies Partial<WebActions>;
