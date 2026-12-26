import type { Page } from "playwright-core";
import type { WebActions } from "./web-action";

const contexts = (page: Page) => page.getByRole("region", { name: "Fleet contexts", exact: true });
const card = (page: Page, context: string) => contexts(page).getByRole("group", { name: `Context ${context}`, exact: true });
const findings = (page: Page) => page.getByRole("region", { name: "Findings", exact: true });
const certificates = (page: Page) => page.getByRole("region", { name: "Certificates", exact: true });
const apis = (page: Page) => page.getByRole("region", { name: "API compatibility", exact: true });

interface Identity { context: string; kind: string; name: string; namespace?: string }
const object = ({ context, kind, namespace, name }: Identity) => `${kind} ${namespace ? `${namespace}/` : ""}${name} on ${context}`;

function expectSame(what: string, shown: string[], expected: string[]) {
	if (JSON.stringify(shown) !== JSON.stringify(expected)) throw new Error(`${what} shows ${JSON.stringify(shown)}`);
}

/** Each row's accessible name is its parts joined with ` · `, and the first part names the object. */
async function expectRow(page: Page, region: "findings" | "certificates", step: Identity & { facts: string[] }) {
	const area = region === "findings" ? findings(page) : certificates(page);
	const start = `Open ${object(step)} · `;
	await area.getByRole("button", { name: start }).first().waitFor();
	const names = await area.getByRole("button").evaluateAll((rows) => rows.map((row) => row.getAttribute("aria-label") ?? ""));
	const own = names.filter((name) => name.startsWith(start));
	if (!own.some((name) => step.facts.every((fact) => name.split(" · ").includes(fact)))) throw new Error(`${object(step)} shows ${JSON.stringify(own)}`);
}

const api = (page: Page, step: { context: string; api: string }) =>
	apis(page).getByRole("group", { name: `${step.api} on ${step.context}`, exact: true });

async function choose(page: Page, label: string, option: string) {
	await page.getByRole("combobox", { name: label, exact: true }).click();
	await page.getByRole("option", { name: option, exact: true }).click();
}

export const fleetActions = {
	async configureFleet(page, step) {
		await page.evaluate(`import('/src/lib/tauri-dev-mock-fleet.ts').then(m => m.configureFleet(${JSON.stringify(step.state)}))`);
	},
	async openFleet(page) {
		await page.getByRole("button", { name: "Compare contexts", exact: true }).click();
		await page.getByRole("heading", { name: "Fleet", exact: true, level: 2 }).waitFor();
	},
	async leaveFleet(page) {
		await page.getByRole("button", { name: "Back to overview", exact: true }).click();
		await page.getByRole("heading", { name: "Fleet", exact: true, level: 2 }).waitFor({ state: "detached" });
	},
	async refreshFleet(page) {
		await page.getByRole("button", { name: "Refresh fleet", exact: true }).click();
	},
	async expectFleetHeadline(page, step) {
		await contexts(page).getByText(step.text, { exact: true }).waitFor();
	},
	async expectFleetContext(page, step) {
		for (const fact of step.facts) {
			const split = fact.indexOf(": ");
			const row = card(page, step.context).locator("dl > div").filter({ has: page.locator("dt").getByText(fact.slice(0, split), { exact: true }) });
			await row.locator("dd").getByText(fact.slice(split + 2), { exact: true }).waitFor();
		}
	},
	async expectFleetContextState(page, step) {
		await card(page, step.context).getByText(step.text, { exact: true }).waitFor();
		if (await card(page, step.context).locator("dl > div").count()) throw new Error(`${step.context} shows counts without a report`);
	},
	async expectFleetGaps(page, step) {
		const list = card(page, step.context).getByRole("list", { name: "Unavailable reads", exact: true });
		if (step.gaps.length) await list.waitFor();
		expectSame(`${step.context} gaps`, (await list.getByRole("listitem").allInnerTexts()).map((line) => line.trim()), step.gaps);
	},
	async setFleetLabels(page, step) {
		await card(page, step.context).getByRole("button", { name: `Edit labels of ${step.context}`, exact: true }).click();
		const dialog = page.getByRole("dialog", { name: `Labels of ${step.context}`, exact: true });
		if (step.environment !== undefined) await dialog.getByRole("textbox", { name: "Environment", exact: true }).fill(step.environment);
		if (step.team !== undefined) await dialog.getByRole("textbox", { name: "Team", exact: true }).fill(step.team);
		await dialog.getByRole("button", { name: "Save labels", exact: true }).click();
		await dialog.waitFor({ state: "detached" });
	},
	async groupFleet(page, step) {
		const group = page.getByRole("group", { name: "Group contexts", exact: true }).or(page.getByRole("radiogroup", { name: "Group contexts", exact: true }));
		await group.getByRole("button", { name: step.by, exact: true }).or(group.getByRole("radio", { name: step.by, exact: true })).click();
	},
	async expectFleetGroup(page, step) {
		await contexts(page).getByRole("heading", { level: 3, name: `${step.label} ${step.contexts.length}`, exact: true }).waitFor();
		const cards = contexts(page).getByRole("list", { name: step.label, exact: true }).getByRole("group", { name: /^Context / });
		expectSame(step.label, await cards.evaluateAll((items) => items.map((item) => item.getAttribute("aria-label")?.slice("Context ".length) ?? "")), step.contexts);
	},
	async filterFleet(page, step) {
		await choose(page, "Show group", step.group);
	},
	async expectFleetContexts(page, step) {
		const cards = contexts(page).getByRole("group", { name: /^Context / });
		await cards.nth(step.contexts.length - 1).waitFor();
		expectSame("Fleet", await cards.evaluateAll((items) => items.map((item) => item.getAttribute("aria-label")?.slice("Context ".length) ?? "")), step.contexts);
	},
	async expectFleetReadOnly(page) {
		const main = contexts(page).or(findings(page)).or(certificates(page));
		if (await main.getByRole("checkbox").count()) throw new Error("The fleet page lets rows be selected");
		const operation = /^(Apply|Delete|Restart|Scale|Sync|Reconcile|Drain|Cordon|Review)\b/;
		if (await main.getByRole("button", { name: operation }).count()) throw new Error("The fleet page offers an operation");
	},
	async chooseFleetBaseline(page, step) {
		await choose(page, "Baseline context", step.context);
	},
	async expectFleetComparison(page, step) {
		const list = card(page, step.context).getByRole("list", { name: /^Compared with / });
		await list.waitFor();
		expectSame(`${step.context} comparison`, (await list.getByRole("listitem").allInnerTexts()).map((line) => line.trim()), step.lines);
	},
	async expectFleetFindingCount(page, step) {
		await findings(page).getByRole("heading", { name: `Findings ${step.count}`, exact: true }).waitFor();
	},
	async expectFleetFindingsIncomplete(page, step) {
		await findings(page).getByRole("heading", { name: "Findings", exact: true }).waitFor();
		for (const text of [step.note, "No findings in what was read."]) await findings(page).getByText(text, { exact: true }).waitFor();
	},
	async expectFleetFinding(page, step) {
		await expectRow(page, "findings", step);
	},
	async openFleetFinding(page, step) {
		await findings(page).getByRole("button", { name: `Open ${object(step)} · ` }).first().click();
	},
	async readFleetTlsSecrets(page) {
		await certificates(page).getByRole("button", { name: "Read TLS Secrets", exact: true }).click();
		await page.getByRole("dialog", { name: "Read TLS Secrets?", exact: true }).getByRole("button", { name: "Read TLS Secrets", exact: true }).click();
	},
	async expectFleetCertificate(page, step) {
		await expectRow(page, "certificates", step);
	},
	async checkFleetApis(page, step) {
		await apis(page).getByRole("textbox", { name: "Target version", exact: true }).fill(step.version ?? "");
		await apis(page).getByRole("button", { name: "Check API versions", exact: true }).click();
	},
	async expectFleetApiSummary(page, step) {
		await apis(page).getByRole("group", { name: `API versions of ${step.context}`, exact: true }).getByText(step.text, { exact: true }).waitFor();
	},
	async expectFleetApi(page, step) {
		const row = api(page, step);
		await row.waitFor();
		const facts = await row.locator("dl > div").evaluateAll((items) => items.map((item) => `${item.querySelector("dt")?.textContent?.trim()}: ${item.querySelector("dd")?.textContent?.trim()}`));
		for (const fact of step.facts) if (!facts.includes(fact)) throw new Error(`${step.api} on ${step.context} shows ${JSON.stringify(facts)}`);
		const evidence = row.getByRole("list", { name: "Evidence of use", exact: true }).getByRole("listitem");
		expectSame(`${step.api} evidence`, (await evidence.allInnerTexts()).map((line) => line.trim()), step.evidence);
	},
	async openFleetEvidence(page, step) {
		await api(page, step).getByRole("button", { name: `Open ${object(step)}` }).first().click();
	},
} satisfies Partial<WebActions>;
