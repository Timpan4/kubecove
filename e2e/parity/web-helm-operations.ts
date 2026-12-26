import type { Locator, Page } from "playwright-core";
import type { WebActions } from "./web-action";

const operations = (page: Page) => page.getByRole("region", { name: "Release operations", exact: true });
const operation = (page: Page, label: string) => operations(page).getByRole("group", { name: label, exact: true });
/** The form, the review and the run share one dialog, and an install shows them on its own page. */
const dialog = (page: Page) => page.getByRole("dialog", { name: /^(Upgrade |Roll back |Uninstall |Review )/ })
	.or(page.getByRole("region", { name: "Install chart", exact: true }));

async function expectLines(section: Locator, name: string, expected: string[]) {
	await section.waitFor();
	const read = () => section.locator("li, dl > div").evaluateAll((items) => items.map((item) => {
		const label = item.querySelector("dt")?.textContent?.trim();
		const value = (item.querySelector("dd") ?? item.querySelector("[data-line]") ?? item).textContent?.trim() ?? "";
		return label ? `${label}: ${value}` : value;
	}));
	const shown = await read();
	if (JSON.stringify(shown) !== JSON.stringify(expected)) throw new Error(`${name} shows ${JSON.stringify(shown)}`);
}

/** Web driver actions. Reviewed Helm release operations and chart sources (ADR 0050). */
export const helmOperationsActions = {
	async configureHelmOperations(page, step) {
		await page.evaluate(`import('/src/lib/tauri-dev-mock-helm-operations.ts').then(m => m.configureHelmOperations(${JSON.stringify(step.state)}))`);
	},
	async expectHelmSubmissions(page, step) {
		const sent = await page.evaluate("import('/src/lib/tauri-dev-mock-helm-operations.ts').then(m => m.helmOperationSubmissions())");
		if (sent !== step.count) throw new Error(`Kubernetes received ${String(sent)} Helm operations, expected ${step.count}`);
	},
	async expectHelmOperations(page, step) {
		await operations(page).getByText(`${step.status}, revision ${step.revision}`, { exact: true }).waitFor();
		const rows = operations(page).getByRole("group");
		await rows.nth(step.labels.length - 1).waitFor();
		const shown = await rows.evaluateAll((items) => items.map((item) => item.getAttribute("aria-label") ?? ""));
		if (JSON.stringify(shown) !== JSON.stringify(step.labels)) throw new Error(`Release operations shows ${JSON.stringify(shown)}`);
	},
	async expectHelmOperation(page, step) {
		const row = operation(page, step.label);
		await row.getByRole("button", { name: step.label, exact: true, disabled: !step.enabled }).waitFor();
		if (step.reason) await row.getByText(step.reason, { exact: true }).waitFor();
	},
	async expectHelmOwner(page, step) {
		const owner = operations(page).getByRole("note", { name: `Managed by ${step.object}`, exact: true });
		await owner.getByText(step.message, { exact: true }).waitFor();
		await owner.getByText(step.source, { exact: true }).waitFor();
	},
	async openHelmOperation(page, step) {
		const from = step.label === "Install chart" ? page.locator("main") : operation(page, step.label);
		await from.getByRole("button", { name: step.label, exact: true }).click();
		await dialog(page).waitFor();
	},
	async approveHelmSource(page, step) {
		await dialog(page).getByRole("button", { name: "Add chart source", exact: true }).click();
		const form = dialog(page).getByRole("group", { name: "Add chart source", exact: true });
		await form.getByLabel("Source name", { exact: true }).fill(step.name);
		await form.getByLabel("Source address", { exact: true }).fill(step.url);
		if (step.username !== undefined) await form.getByLabel("Username (optional)", { exact: true }).fill(step.username);
		if (step.password !== undefined) await form.getByLabel("Password or token (optional)", { exact: true }).fill(step.password);
		await form.getByRole("button", { name: "Approve source", exact: true }).click();
		await form.waitFor({ state: "detached" });
	},
	async expectHelmSource(page, step) {
		await dialog(page).getByRole("radio", { name: step.name, exact: true, checked: true }).waitFor();
		await dialog(page).getByText(step.detail, { exact: true }).waitFor();
		await dialog(page).getByRole("button", { name: "Add chart source", exact: true }).click();
		const form = dialog(page).getByRole("group", { name: "Add chart source", exact: true });
		const left = await form.locator("input").evaluateAll((fields: HTMLInputElement[]) => fields.filter(({ value }) => value !== "").length);
		if (left) throw new Error(`${left} chart source fields kept their text after the approval`);
		await form.getByRole("button", { name: "Cancel", exact: true }).click();
	},
	async chooseHelmChart(page, step) {
		const form = dialog(page);
		await form.getByRole("radio", { name: step.source, exact: true }).check();
		await form.getByLabel("Chart name", { exact: true }).fill(step.chart);
		await form.getByRole("button", { name: "Load versions", exact: true }).click();
		await form.getByRole("radio", { name: step.version, exact: true }).check();
		await form.getByRole("button", { name: "Fetch chart", exact: true }).click();
		await form.getByRole("group", { name: "Selected chart", exact: true }).getByText(`${step.chart} ${step.version}`, { exact: true }).waitFor();
	},
	async expectHelmChart(page, step) {
		const chart = dialog(page).getByRole("group", { name: "Selected chart", exact: true });
		await chart.getByText(step.chart, { exact: true }).waitFor();
		await chart.getByText(step.digest, { exact: true }).waitFor();
	},
	async fillHelmOperation(page, step) {
		const form = dialog(page);
		if (step.release !== undefined) await form.getByLabel("Release name", { exact: true }).fill(step.release);
		if (step.namespace !== undefined) await form.getByLabel("Namespace", { exact: true }).fill(step.namespace);
		if (step.values !== undefined) await form.getByLabel("Values", { exact: true }).fill(step.values);
		if (step.revision !== undefined) await form.getByRole("radio", { name: `Revision ${step.revision}`, exact: true }).check();
	},
	async reviewHelmOperation(page, step) {
		await dialog(page).getByRole("button", { name: step.label, exact: true }).click();
	},
	async expectHelmReview(page, step) {
		const review = dialog(page);
		await review.getByRole("heading", { name: step.title, exact: true }).waitFor();
		await review.getByText(step.effect, { exact: true }).waitFor();
		// The install page also names the context in its header.
		await review.getByText(`Context: ${step.context}`, { exact: true }).and(page.locator("p")).waitFor();
	},
	async expectHelmReviewSection(page, step) {
		const group = dialog(page).getByRole("group", { name: step.section, exact: true });
		await expectLines(group, step.section, step.lines);
		if (step.section === "Objects") {
			const text = await group.innerText();
			for (const line of step.lines) {
				const target = /^(.+): (?:Kept|No change)$/.exec(line)?.[1];
				if (target && (text.includes(`Delete ${target}.`) || text.includes(`Update ${target}.`))) throw new Error(`Contradictory Helm effect for ${target}`);
			}
		}
	},
	async expectHelmNotice(page, step) {
		await dialog(page).getByRole("list", { name: "Review notices", exact: true }).getByText(step.text, { exact: true }).waitFor();
	},
	async expectHelmHookEffect(page, step) {
		await dialog(page).getByRole("group", { name: "Hooks", exact: true }).getByText(step.text, { exact: true }).waitFor();
	},
	async showHelmUnchanged(page, step) {
		await dialog(page).getByRole("button", { name: step.label, exact: true }).click();
	},
	async expectHelmValuesProblem(page, step) {
		const values = dialog(page).getByLabel("Values", { exact: true });
		await values.and(page.locator("[aria-invalid='true']")).waitFor();
		const problems = page.locator(`[id="${await values.getAttribute("aria-describedby")}"]`);
		await problems.getByText(step.text, { exact: true }).waitFor();
	},
	async expectHelmReviewBlocked(page, step) {
		await dialog(page).getByRole("alert").getByText(step.text, { exact: true }).waitFor();
		if (await dialog(page).getByRole("button", { name: / release$/ }).count()) throw new Error("A blocked Helm review offers a confirmation");
	},
	async expectHelmReviewError(page, step) {
		await dialog(page).getByRole("alert").getByText(step.text, { exact: true }).waitFor();
	},
	async changeHelmOperation(page) {
		await dialog(page).getByRole("button", { name: "Change", exact: true }).click();
	},
	async confirmHelmOperation(page, step) {
		await dialog(page).getByRole("button", { name: step.label, exact: true }).click();
	},
	async expectHelmRun(page, step) {
		const run = dialog(page).getByRole("status");
		await run.getByText(step.status, { exact: true }).waitFor();
		await run.getByText(step.message, { exact: true }).waitFor();
		const timing = await dialog(page).locator("p").filter({ hasText: /^Started / }).innerText();
		if (timing.includes(", ended ") !== (step.status !== "Running")) throw new Error(`Unexpected Helm timing: ${timing}`);
	},
	async expectHelmRunSection(page, step) {
		await expectLines(dialog(page).getByRole("group", { name: step.section, exact: true }), step.section, step.lines);
	},
	async stopHelmRun(page) {
		await dialog(page).getByRole("button", { name: "Stop", exact: true }).click();
	},
} satisfies Partial<WebActions>;
