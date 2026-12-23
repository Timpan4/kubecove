import { localClock } from "./log-clock";
import { escapeRegExp } from "./web-locators";
import type { WebActions } from "./web-action";

/** Where each time shows, and how many characters of `YYYY-MM-DD HH:MM:SS.mmm` its precision keeps. */
const INCIDENT_TIMES = {
	guide: { within: "[data-incident-guide]", length: 19 },
	rollout: { within: "[data-incident-guide]", length: 16 },
	summary: { within: '[data-details-section="incident"]', length: 23 },
};

/** Incident handoffs, the header update control, and latency report copy. */
export const incidentDiagnosticsActions = {
	async openIncidentResources(page) {
		await page.getByRole("button", { name: "Open resources", exact: true }).click();
	},
	async updateStatusControl(page, step) {
		const dialog = page.getByRole("dialog", { name: "App updates", exact: true });
		if (step.control === "Open") {
			await page.getByRole("button", { name: /^(Check for updates|Update available|Checking for updates|Update check failed|Restart to finish update)$/ }).click();
		} else if (step.control === "Escape") {
			await page.keyboard.press("Escape");
		} else {
			await dialog.getByRole("button", { name: step.control, exact: true }).click();
			if (step.control === "Later") await dialog.waitFor({ state: "hidden" });
		}
	},
	async expectUpdateControl(page, step) {
		// The header control is named by its state tooltip, as the GPUI trigger's label is.
		await page.getByRole("button", { name: step.label, exact: true }).waitFor();
	},
	async copyLatencyReport(page) {
		await page.evaluate(() => {
			Object.defineProperty(navigator, "clipboard", { configurable: true, value: {
				writeText: async (value: string) => { document.documentElement.dataset.latencyCopy = value; },
			} });
		});
		await page.getByText("Latency report", { exact: true }).locator("xpath=../..")
			.getByRole("button", { name: "Copy", exact: true }).click();
	},
	async expectLatencyReportCopy(page, step) {
		await page.waitForFunction((expected) => (document.documentElement.dataset.latencyCopy ?? "").includes(expected), step.contains);
	},
	async filterIncidents(page, step) {
		await page.locator('[aria-label="Filter incident signals"]').getByRole("button", { name: new RegExp(`^${escapeRegExp(step.filter)} \\d+$`) }).click();
	},
	async expectIncidentTime(page, step) {
		const { within, length } = INCIDENT_TIMES[step.place];
		const utc = new Date(step.utc).toISOString().replace("T", " ").slice(0, -1);
		const shown = step.zone === "utc" ? `${utc.slice(0, length)} UTC` : localClock(step.utc).slice(0, length);
		await page.locator(within).locator("time").filter({ hasText: new RegExp(`^\\s*${escapeRegExp(shown)}\\s*$`) }).first().waitFor();
	},
	async expectIncidentGuide(page, step) {
		await page.getByRole("heading", { level: 3, name: step.title, exact: true }).waitFor();
	},
} satisfies Partial<WebActions>;
