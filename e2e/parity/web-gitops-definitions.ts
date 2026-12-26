import type { Page } from "playwright-core";
import type { WebActions } from "./web-action";

/** Web driver actions. Drafts and reviewed changes of Argo CD and Flux definitions (ADR 0051). */
const MOCKS = "import('/src/lib/tauri-dev-mock-gitops-definitions.ts')";
const draft = (page: Page) => page.getByRole("dialog", { name: "Definition draft", exact: true });
const button = (page: Page, name: string) => draft(page).getByRole("button", { name, exact: true });
/** The shared Plan review and run on top of the draft. */
const plan = (page: Page) => page.getByRole("dialog", { name: /^(Review )?(definition change|retirement)( progress| result)?$/i });
const field = (page: Page, label: string) => draft(page).getByRole("textbox", { name: label, exact: true });
const yaml = (page: Page) => draft(page).getByRole("textbox", { name: "Definition YAML", exact: true });
const server = (page: Page) => draft(page).getByRole("checkbox", { name: "Use the connected Argo CD server", exact: true });
const lines = (page: Page, group: string) => draft(page).getByRole("group", { name: group, exact: true }).getByRole("listitem");

async function expectLines(page: Page, group: string, expected: string[]) {
	await lines(page, group).first().waitFor();
	const shown = (await lines(page, group).allTextContents()).map((line) => line.replace(/\s+/g, " ").trim());
	if (JSON.stringify(shown) !== JSON.stringify(expected)) throw new Error(`${group} shows ${JSON.stringify(shown)}`);
}

/** The shared Plan view titles an object `Apply Kind namespace/name` and shows its state in a badge. */
async function expectPlanItems(page: Page, list: string, line: (title: string, state: string) => string, expected: string[]) {
	const items = plan(page).getByRole("list", { name: list, exact: true }).locator(":scope > li");
	await items.first().waitFor();
	const shown = await items.evaluateAll((rows) => rows.map((row) => ({
		title: row.querySelector("[data-plan-item-title]")?.textContent?.trim() ?? "",
		state: row.querySelector("[data-slot=badge]")?.textContent?.trim() ?? "",
	})));
	const found = shown.map(({ title, state }) => line(title, state));
	if (JSON.stringify(found) !== JSON.stringify(expected)) throw new Error(`${list} shows ${JSON.stringify(found)}`);
}

export const gitopsDefinitionsActions = {
	async configureGitopsDefinitions(page, step) {
		await page.evaluate(`${MOCKS}.then(m => m.configureGitopsDefinitions(${JSON.stringify(step.state)}))`);
	},
	async expectDefinitionWrites(page, step) {
		const sent = await page.evaluate(`${MOCKS}.then(m => m.gitopsDefinitionWrites())`);
		if (sent !== step.count) throw new Error(`Kubernetes received ${String(sent)} definition writes, expected ${step.count}`);
	},
	async startDefinitionDraft(page, step) {
		await page.getByRole("button", { name: "New definition", exact: true }).click();
		await button(page, step.template).click();
	},
	async openDefinition(page) {
		await page.getByRole("button", { name: "Edit definition", exact: true }).click();
		await draft(page).waitFor();
	},
	async closeDefinition(page) {
		await button(page, "Close").click();
		await draft(page).waitFor({ state: "detached" });
	},
	async startDefinitionFromPage(page, step) {
		await page.getByRole("region", { name: "Templates", exact: true }).getByRole("button", { name: step.template, exact: true }).click();
		await draft(page).waitFor();
	},
	async expectDefinitionDrafts(page, step) {
		const region = page.getByRole("region", { name: "Open drafts", exact: true });
		if (!step.drafts.length) {
			await region.getByText("No drafts", { exact: true }).waitFor();
			return;
		}
		const titles = region.locator("[data-definition-draft]");
		await titles.first().waitFor();
		const shown = await titles.allTextContents();
		if (JSON.stringify(shown) !== JSON.stringify(step.drafts)) throw new Error(`Open drafts shows ${JSON.stringify(shown)}`);
	},
	async openDefinitionDraft(page, step) {
		await page.getByRole("button", { name: `Open draft ${step.draft}`, exact: true }).click();
		await yaml(page).waitFor();
	},
	async discardDefinitionDraft(page, step) {
		await page.getByRole("button", { name: `Discard draft ${step.draft}`, exact: true }).click();
	},
	async setDefinitionField(page, step) {
		await field(page, step.label).fill(step.value);
	},
	async expectDefinitionField(page, step) {
		const input = field(page, step.label);
		await input.waitFor();
		if (await input.inputValue() !== step.value) throw new Error(`${step.label} is ${await input.inputValue()}`);
		const described = await input.getAttribute("aria-describedby");
		const said = described ? (await draft(page).locator(`[id="${described}"]`).textContent())?.trim() : undefined;
		if (said !== step.error) throw new Error(`${step.label} says ${String(said)}`);
	},
	async expectDefinitionYaml(page, step) {
		await yaml(page).waitFor();
		const text = await yaml(page).inputValue();
		if (!text.split("\n").includes(step.line)) throw new Error(`The YAML has no line ${step.line}:\n${text}`);
	},
	async expectNoDefinitionPreview(page) {
		await draft(page).getByRole("region", { name: "Preview", exact: true }).waitFor({ state: "detached" });
		for (const name of ["Review direct change", "Export YAML"]) if (await button(page, name).count()) throw new Error(`${name} is offered without a preview`);
	},
	async expectDefinitionRoute(page, step) {
		await draft(page).getByRole("group", { name: "Where to change it", exact: true }).getByText(step.text, { exact: true }).waitFor();
	},
	async openDefinitionParent(page, step) {
		await button(page, `Open ${step.object}`).click();
	},
	async editDefinition(page, step) {
		await draft(page).getByRole("tab", { name: step.file, exact: true }).click();
		const editor = yaml(page);
		const before = await editor.inputValue();
		if (!before.includes(step.from)) throw new Error(`${step.file} does not contain ${step.from}`);
		await editor.fill(before.replace(step.from, step.to));
	},
	async setDefinitionServer(page, step) {
		await server(page).setChecked(step.on);
	},
	async expectDefinitionServer(page, step) {
		await yaml(page).waitFor();
		await server(page).waitFor({ state: step.offered ? "visible" : "detached" });
		if (step.offered && await server(page).isChecked() !== step.on) throw new Error(`The connected server is ${step.on ? "not " : ""}used`);
	},
	async previewDefinition(page) {
		await button(page, "Preview").click();
	},
	async expectDefinitionPreview(page, step) {
		const status = draft(page).getByRole("status");
		await status.getByText(step.status, { exact: true }).waitFor();
		await draft(page).getByText(`Context: ${step.context}`, { exact: true }).waitFor();
	},
	async expectDefinitionSection(page, step) {
		await expectLines(page, step.section, step.lines);
		if (step.note) await draft(page).getByRole("group", { name: step.section, exact: true }).getByText(step.note, { exact: true }).waitFor();
	},
	async expectDefinitionDifference(page, step) {
		const difference = draft(page).getByRole("group", { name: `Difference for ${step.object}`, exact: true });
		await difference.getByText(step.basis, { exact: true }).waitFor();
		if (step.withheld) {
			await difference.getByText(step.withheld, { exact: true }).waitFor();
			if (await difference.locator("pre").count()) throw new Error(`${step.object} shows a patch that must be withheld`);
		}
		if (step.lines) {
			// Each line starts with its diff marker.
			const shown = (await difference.locator("pre").textContent() ?? "").split("\n").map((line) => line.slice(1));
			for (const line of step.lines) if (!shown.includes(line)) throw new Error(`${step.object} shows no line ${line}`);
		}
	},
	async expectDefinitionExportOnly(page, step) {
		await draft(page).getByText(step.reason, { exact: true }).waitFor();
		await draft(page).getByRole("button", { name: "Review direct change", exact: true, disabled: true }).waitFor();
		await draft(page).getByRole("button", { name: "Export YAML", exact: true, disabled: false }).waitFor();
	},
	async exportDefinition(page, step) {
		const saved: string[] = [];
		const listen = (download: { suggestedFilename(): string }) => { saved.push(download.suggestedFilename()); };
		page.on("download", listen);
		await button(page, "Export YAML").click();
		await draft(page).getByText(`Exported ${step.files.join(", ")}`, { exact: true }).waitFor();
		page.off("download", listen);
		if (JSON.stringify(saved) !== JSON.stringify(step.files)) throw new Error(`Exported ${JSON.stringify(saved)}`);
	},
	async chooseDefinitionRetirement(page, step) {
		await button(page, "Retire").click();
		await draft(page).getByRole("radio", { name: step.mode, exact: true }).click();
	},
	async reviewDefinition(page) {
		await draft(page).getByRole("button", { name: /^Review (direct change|retirement)$/ }).click();
	},
	async expectDefinitionReview(page, step) {
		await expectPlanItems(page, "Plan objects", (title) => title.replace(" ", ": "), step.items);
		if (step.notices) {
			const notices = await plan(page).getByRole("list", { name: "Plan notices" }).getByRole("listitem").allTextContents();
			if (JSON.stringify(notices) !== JSON.stringify(step.notices)) throw new Error(`Unexpected review notices: ${JSON.stringify(notices)}`);
		}
		// The backend always stops a definition Plan at the first failure, so there is no choice.
		if (step.items.length > 1) await plan(page).getByText("This Plan stops at the first failure.", { exact: true }).waitFor();
		if (await plan(page).getByRole("group", { name: "If an object fails", exact: true }).count()) throw new Error("The review offers a failure policy");
	},
	async expectDefinitionError(page, step) {
		await plan(page).getByRole("alert").getByText(step.text, { exact: true }).waitFor();
	},
	async startDefinitionPlan(page) {
		// Pressed twice at once, because a second press must not start it again.
		await plan(page).getByRole("button", { name: /^(Create|Edit|Delete|Change) \d+ objects?$/ }).evaluate((confirm: HTMLElement) => {
			confirm.click();
			confirm.click();
		});
	},
	async expectDefinitionRun(page, step) {
		await plan(page).getByRole("status").getByText(step.status, { exact: true }).waitFor();
		await expectPlanItems(page, "Plan results", (title, state) => `${state}: ${title.slice(title.indexOf(" ") + 1)}`, step.items);
	},
} satisfies Partial<WebActions>;
