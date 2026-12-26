import type { Page } from "playwright-core";
import type { WebActions } from "./web-action";

const MOCK = "import('/src/lib/tauri-dev-mock-external-metrics.ts')";
const history = (page: Page) => page.getByRole("region", { name: "Metric history", exact: true });
const metric = (page: Page, name: string) => history(page).getByRole("group", { name, exact: true });
const providers = (page: Page) => page.getByRole("dialog", { name: "Metrics providers", exact: true });
const provider = (page: Page, name: string) => providers(page).getByRole("group", { name, exact: true });
const workloadCost = (page: Page) => page.getByRole("region", { name: "Workload cost", exact: true });
const cost = (page: Page) => page.getByRole("region", { name: "Cost allocation", exact: true });

function expectSame(what: string, shown: string[], expected: string[]) {
	if (JSON.stringify(shown) !== JSON.stringify(expected)) throw new Error(`${what} shows ${JSON.stringify(shown)}`);
}

export const externalMetricsActions = {
	async configureExternalMetrics(page, step) {
		await page.evaluate(`${MOCK}.then(m => m.configureExternalMetrics(${JSON.stringify(step.state)}))`);
	},
	async expectExternalMetricsQueries(page, step) {
		const sent = await page.evaluate(`${MOCK}.then(m => m.externalMetricsQueries())`);
		if (sent !== step.count) throw new Error(`The provider received ${String(sent)} queries, expected ${step.count}`);
	},
	async openMetricHistory(page) {
		await history(page).getByRole("button", { name: "Metric history", exact: true, expanded: false }).click();
	},
	async expectMetricHistoryText(page, step) {
		await history(page).getByText(step.text, { exact: true }).waitFor();
	},
	async expectMetricHistory(page, step) {
		const row = metric(page, step.metric);
		await row.getByText(step.coverage, { exact: true }).waitFor();
		if (step.message) await row.getByText(step.message, { exact: true }).waitFor();
		if (step.series) expectSame(step.metric, await row.getByRole("listitem").evaluateAll((items) => items.map((item) => item.getAttribute("aria-label") ?? "")), step.series);
	},
	async expectMetricHistoryError(page, step) {
		await history(page).getByRole("alert").getByText(step.text, { exact: true }).waitFor();
		if (await history(page).getByRole("group").count()) throw new Error("Metrics show although the Pods could not be read");
	},
	async chooseMetricRange(page, step) {
		await history(page).getByRole("radiogroup", { name: "Time range", exact: true }).getByRole("radio", { name: step.range, exact: true }).click();
	},
	async readMetricSample(page, step) {
		const chart = metric(page, step.metric).getByRole("slider", { name: `${step.metric} samples`, exact: true });
		await chart.press("End");
		for (let tens = Math.floor(step.back / 10); tens > 0; tens -= 1) await chart.press("PageUp");
		for (let ones = step.back % 10; ones > 0; ones -= 1) await chart.press("ArrowLeft");
	},
	async openMetricsProviders(page) {
		await page.getByRole("button", { name: "Manage providers", exact: true }).click();
		await providers(page).waitFor();
	},
	async closeMetricsProviders(page) {
		await providers(page).getByRole("button", { name: "Done", exact: true }).click();
		await providers(page).waitFor({ state: "detached" });
	},
	async expectMetricsProviders(page, step) {
		const rows = providers(page).getByRole("group");
		if (step.providers.length) await rows.nth(step.providers.length - 1).waitFor();
		else await providers(page).getByText("No provider is registered for this context.", { exact: true }).waitFor();
		expectSame("Metrics providers", await rows.evaluateAll((items) => items.map((item) => item.getAttribute("aria-label") ?? "")), step.providers);
	},
	async expectMetricsProvider(page, step) {
		const row = provider(page, step.name);
		await row.getByText(step.endpoint, { exact: true }).waitFor();
		await row.getByText("Set by the server operator", { exact: true }).waitFor({ state: step.managed ? "visible" : "detached" });
		if (await row.getByRole("button", { name: `Remove ${step.name}`, exact: true }).count() !== (step.managed ? 0 : 1)) throw new Error(`${step.name} has the wrong actions`);
	},
	async checkMetricsProvider(page, step) {
		await provider(page, step.name).getByRole("button", { name: `Check ${step.name}`, exact: true }).click();
	},
	async expectMetricsProviderCheck(page, step) {
		const answer = provider(page, step.name).getByRole("status");
		await answer.getByText(step.state, { exact: true }).waitFor();
		await answer.getByText(step.message, { exact: true }).waitFor();
	},
	async removeMetricsProvider(page, step) {
		await provider(page, step.name).getByRole("button", { name: `Remove ${step.name}`, exact: true }).click();
	},
	async addMetricsProvider(page) {
		await providers(page).getByRole("button", { name: "Add provider", exact: true }).click();
	},
	async expectMetricsProviderUrlOffered(page, step) {
		const connection = providers(page).getByRole("radiogroup", { name: "Connection", exact: true });
		await connection.waitFor();
		if (await connection.getByRole("radio", { name: "URL", exact: true }).count() !== (step.offered ? 1 : 0)) throw new Error("The form offers the wrong connections");
	},
	async chooseMetricsProviderOption(page, step) {
		await providers(page).getByRole("radiogroup", { name: step.field, exact: true }).getByRole("radio", { name: step.value, exact: true }).click();
	},
	async fillMetricsProviderField(page, step) {
		await providers(page).getByLabel(step.field, { exact: true }).fill(step.value);
	},
	async saveMetricsProvider(page) {
		await providers(page).getByRole("button", { name: "Save provider", exact: true }).click();
	},
	async expectSettingsProviders(page, step) {
		const rows = page.getByRole("group").filter({ has: page.getByRole("button", { name: /^Check / }) });
		if (step.providers.length) await rows.nth(step.providers.length - 1).waitFor();
		else await page.getByText("No provider is registered for this context.", { exact: true }).waitFor();
		expectSame("Settings", await rows.evaluateAll((items) => items.map((item) => item.getAttribute("aria-label") ?? "")), step.providers);
	},
	async openCostAllocation(page) {
		await cost(page).getByRole("button", { name: "Cost allocation", exact: true, expanded: false }).click();
	},
	async expectCostText(page, step) {
		await cost(page).getByText(step.text, { exact: true }).waitFor();
	},
	async expectCostRow(page, step) {
		const row = cost(page).getByRole("row").filter({ has: page.getByRole("rowheader", { name: step.name, exact: true }) });
		await row.waitFor();
		expectSame(step.name, (await row.getByRole("cell").allTextContents()).map((text) => text.trim()), step.cells);
	},
	async groupCostBy(page, step) {
		await cost(page).getByRole("radiogroup", { name: "Group by", exact: true }).getByRole("radio", { name: step.grouping, exact: true }).click();
	},
	async openWorkloadCost(page) {
		await workloadCost(page).getByRole("button", { name: "Workload cost", exact: true, expanded: false }).click();
	},
	async expectWorkloadCostText(page, step) {
		await workloadCost(page).getByText(step.text, { exact: true }).waitFor();
	},
	async expectWorkloadCost(page, step) {
		const rows = workloadCost(page).getByRole("row").filter({ has: page.getByRole("rowheader") });
		await rows.first().waitFor();
		expectSame("Workload cost", (await rows.locator("th,td").allTextContents()).map((text) => text.trim()), [step.name, ...step.cells]);
	},
} satisfies Partial<WebActions>;
