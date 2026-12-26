import type { Page } from "playwright-core";
import type { WebActions } from "./web-action";
import { escapeRegExp } from "./web-locators";

const failures = (page: Page, provider: string) => page.getByRole("region", { name: `${provider} shared failures`, exact: true });
const cause = (page: Page, provider: string, label: string) => failures(page, provider).getByRole("group", { name: label, exact: true });
const administration = (page: Page, provider: string) => page.getByRole("region", { name: `${provider} administration`, exact: true });
const section = (page: Page, provider: string, name: string) => administration(page, provider).getByRole("group", { name, exact: true });

const form = (page: Page, name: string) => administration(page, "Argo CD").getByRole("form", { name, exact: true });

const adminRow = (page: Page, step: { provider: string; section: string; name: string }) => section(page, step.provider, step.section).getByRole("listitem", { name: new RegExp(`^${escapeRegExp(step.name)}( ·|$)`) });

async function consumers(list: ReturnType<typeof cause>, expected: string[]) {
	const rows = list.getByRole("button", { name: /^Open / });
	await rows.first().waitFor();
	const labels = await rows.evaluateAll((buttons) => buttons.map((button) => button.getAttribute("aria-label") ?? ""));
	const shown = labels.map((label) => label.split(" · ")[0].replace(/^Open /, ""));
	if (JSON.stringify(shown) !== JSON.stringify(expected)) throw new Error(`Expected ${expected.join(", ")}: ${shown.join(", ")}`);
}

export const gitopsAdminActions = {
	async configureGitOpsAdmin(page, step) {
		await page.evaluate(`import('/src/lib/tauri-dev-mock-gitops-admin.ts').then(m => m.configureGitOpsAdmin(${JSON.stringify(step.mode)}))`);
		const refresh = page.getByRole("button", { name: "Refresh administration", exact: true });
		await refresh.click();
		// The button is disabled while it reads. Later steps must not see the rows of the mode before.
		await refresh.and(page.locator(":enabled")).waitFor();
	},
	async expectSharedFailure(page, step) {
		const group = cause(page, step.provider, step.cause);
		for (const text of [step.affected, step.message, step.hidden, step.since]) if (text) await group.getByText(text, { exact: true }).first().waitFor();
	},
	async expectNoSharedFailures(page, step) {
		await failures(page, step.provider).waitFor({ state: "detached" });
	},
	async toggleSharedFailure(page, step) {
		const toggle = (verb: string, expanded: boolean) => cause(page, step.provider, step.cause).getByRole("button", { name: `${verb} objects affected by ${step.cause}`, exact: true, expanded });
		await toggle(step.expanded ? "Show" : "Hide", !step.expanded).click();
		await toggle(step.expanded ? "Hide" : "Show", step.expanded).waitFor();
	},
	async expectAffectedConsumers(page, step) {
		await consumers(cause(page, step.provider, step.cause), step.consumers);
	},
	async expectIndependentFailures(page, step) {
		await consumers(cause(page, step.provider, "Independent failures"), step.consumers);
	},
	async openAffectedConsumer(page, step) {
		await cause(page, step.provider, step.cause).getByRole("button", { name: new RegExp(`^Open ${escapeRegExp(step.consumer)}( ·|$)`) }).click();
	},
	async expectAdministrationDenied(page, step) {
		const panel = administration(page, step.provider);
		await panel.getByText(step.reason, { exact: true }).waitFor();
		if (await panel.getByRole("group").count()) throw new Error("A denied administration lists its content");
		if (await panel.getByRole("button").count()) throw new Error("A denied administration offers an action");
	},
	async expectAdministrationRow(page, step) {
		const label = await adminRow(page, step).getAttribute("aria-label");
		for (const fact of step.facts) if (!label?.split(" · ").includes(fact)) throw new Error(`${step.name} lacks ${fact}: ${label}`);
	},
	async expectAdministrationNotes(page, step) {
		const notes = adminRow(page, step).locator("[data-row-note]");
		await notes.first().waitFor();
		const shown = (await notes.allTextContents()).map((note) => note.trim());
		if (JSON.stringify(shown) !== JSON.stringify(step.notes)) throw new Error(`Expected ${step.notes.join(" | ")}: ${shown.join(" | ")}`);
	},
	async expectNoAdministrationSection(page, step) {
		await administration(page, step.provider).getByRole("group").first().waitFor();
		await section(page, step.provider, step.section).waitFor({ state: "detached" });
	},
	async reviewAdministration(page, step) {
		await section(page, "Argo CD", step.section).getByRole("button", { name: `${step.label} ${step.name}`, exact: true }).click();
	},
	async openAdministrationForm(page, step) {
		await administration(page, "Argo CD").getByRole("button", { name: step.form, exact: true }).press("Enter");
		await form(page, step.form).locator(":focus").waitFor();
	},
	async fillAdministrationForm(page, step) {
		const fields = form(page, step.form);
		for (const { label, value } of step.fields) {
			if (label === "Credential Secret") {
				await fields.getByLabel(label, { exact: true }).click();
				await page.getByRole("option", { name: value, exact: true }).click();
			} else if (label === "Type" || label === "Orphan monitoring") {
				await fields.getByRole("radiogroup", { name: label, exact: true }).getByRole("radio", { name: value, exact: true }).click();
			} else await fields.getByRole("textbox", { name: label, exact: true }).fill(value);
		}
	},
	async submitAdministrationForm(page, step) {
		const fields = form(page, step.form);
		if (step.enter) await fields.getByRole("textbox", { name: step.enter, exact: true }).press("Enter");
		else await fields.getByRole("button", { name: "Review change", exact: true }).click();
	},
	async cancelAdministrationForm(page, step) {
		await form(page, step.form).getByRole("button", { name: "Cancel", exact: true }).click();
		await form(page, step.form).waitFor({ state: "detached" });
		await administration(page, "Argo CD").getByRole("button", { name: step.form, exact: true }).and(page.locator(":focus")).waitFor();
	},
	async expectAdministrationFormNote(page, step) {
		await form(page, step.form).getByText(step.text, { exact: true }).waitFor();
	},
	async expectAdministrationFormError(page, step) {
		await form(page, step.form).getByRole("alert").getByText(step.text, { exact: true }).waitFor();
		if (await page.getByRole("dialog").count()) throw new Error("A refused form opened a review");
	},
	async expectNoAdministrationForm(page, step) {
		await form(page, step.form).waitFor({ state: "detached" });
	},
	async expectAdministrationReview(page, step) {
		const dialog = page.getByRole("dialog");
		for (const text of [step.object, step.effect, ...step.uses]) await dialog.getByText(text).first().waitFor();
	},
	async exportFluxAdministration(page, step) {
		const panel = administration(page, "Flux");
		if (step.version) await panel.getByRole("textbox", { name: "Flux version", exact: true }).fill(step.version);
		await panel.getByRole("button", { name: `Prepare ${step.purpose.toLowerCase()} files`, exact: true }).click();
	},
	async expectFluxAdministrationExport(page, step) {
		const panel = administration(page, "Flux").getByRole("group", { name: "Files for the owning repository", exact: true });
		for (const text of [step.repository, step.path, step.notice, step.step]) if (text) await panel.getByText(text, { exact: true }).first().waitFor();
		const downloads = await panel.getByRole("button", { name: /^Download / }).count();
		if (downloads !== (step.path ? 1 : 0)) throw new Error(`The export offers ${downloads} downloads`);
	},
	async downloadFluxAdministrationFile(page, step) {
		const [download] = await Promise.all([page.waitForEvent("download"), administration(page, "Flux").getByRole("button", { name: `Download ${step.path}`, exact: true }).click()]);
		if (download.suggestedFilename() !== step.name) throw new Error(`The file is named ${download.suggestedFilename()}`);
	},
} satisfies Partial<WebActions>;
