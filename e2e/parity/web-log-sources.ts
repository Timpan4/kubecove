import type { Page } from "playwright-core";
import type { WebActions } from "./web-action";

const podsModule = "/src/lib/tauri-dev-mock-log-pods.ts";
const trigger = (page: Page) => page.getByRole("button", { name: /^Log Pods and containers, / });
const picker = (page: Page) => page.locator('[data-slot="popover-content"]').filter({ has: page.getByRole("switch", { name: "Follow new Pods", exact: true }) });

async function expectEqual<Value>(page: Page, what: string, read: () => Promise<Value>, expected: Value): Promise<void> {
	const wanted = JSON.stringify(expected);
	let actual = "";
	for (let attempt = 0; attempt < 100; attempt += 1) {
		actual = JSON.stringify(await read());
		if (actual === wanted) return;
		await page.waitForTimeout(50);
	}
	throw new Error(`${what}: expected ${wanted}, found ${actual}`);
}

/** The log view's Pod picker and gap notices (`LogSources.svelte`, `log-sources.ts`). */
export const logSourcesActions = {
	async logPodsEvent(page, step) {
		await page.evaluate(async ({ path, event }) => (await import(path)).logPodsEvent(event), { path: podsModule, event: step.event });
	},
	async logSourcesControl(page, step) {
		if (step.operation === "open") {
			await trigger(page).click();
			await picker(page).waitFor();
		} else if (step.operation === "close") {
			await page.keyboard.press("Escape");
			await picker(page).waitFor({ state: "detached" });
		} else if (step.operation === "follow") await picker(page).getByRole("switch", { name: "Follow new Pods", exact: true }).click();
		else await picker(page).getByRole("checkbox", { name: `Include ${step.operation === "pod" ? "Pod" : "container"} ${step.name}`, exact: true }).click();
	},
	async expectLogSources(page, step) {
		await expectEqual(page, "Log sources", () => picker(page).locator("[data-log-source-state]").evaluateAll((states) =>
			states.map((state) => `${state.closest("[data-log-pod]")?.getAttribute("data-log-pod")}/${state.textContent?.trim()}`)), step.sources);
		await expectEqual(page, "Follow new Pods", async () => await picker(page).getByRole("switch", { name: "Follow new Pods", exact: true }).getAttribute("aria-checked") === "true", step.follow);
	},
	async expectLogSelection(page, step) {
		const text = async (selector: string) => (await page.locator(selector).allTextContents()).join(" ").trim();
		await expectEqual(page, "Selected Pods", async () => (await trigger(page).textContent())?.trim(), step.pods);
		await expectEqual(page, "Pods control name", () => trigger(page).getAttribute("aria-label"), step.name);
		await expectEqual(page, "Log state", () => page.locator("[data-log-status] > span:not(:empty)").first().textContent(), step.state);
		await expectEqual(page, "Selection notice", () => text("[data-log-nothing-selected]"), step.notice);
		if (step.coverage !== undefined) await expectEqual(page, "Container coverage", () => text("[data-log-coverage]"), step.coverage);
	},
	async expectLogNotices(page, step) {
		const text = async (selector: string) => (await page.locator(selector).allTextContents()).join(" ").trim();
		await expectEqual(page, "Log problems", () => text("[data-log-problems]"), step.problems);
		await expectEqual(page, "Log notes", () => text("[data-log-notes]"), step.notes);
	},
	async expectLogRowSources(page, step) {
		await expectEqual(page, "Log row sources", () => page.locator("[data-log-row]").evaluateAll((rows) =>
			rows.map((row) => row.querySelector("[data-log-source]")?.textContent?.trim() ?? "")), step.sources);
		const cut = await page.locator("[data-log-source-suffix]").evaluateAll((sources) => sources
			.filter((source) => source.scrollWidth > source.clientWidth).map((source) => source.textContent));
		if (cut.length > 0) throw new Error(`Log rows cut off the UID or container: ${cut.join(", ")}`);
	},
	async expectLogIdentity(page, step) {
		const row = page.locator('[data-log-row][role="button"]').filter({ has: page.getByText(step.line, { exact: true }) });
		await expectEqual(page, "Log line identity", async () => (await row.locator("[data-log-identity]").textContent())?.trim(), step.identity);
	},
	async expectLogPodStreams(page, step) {
		await expectEqual(page, "Open Pod log streams", () => page.evaluate(async (path): Promise<number> => (await import(path)).openLogPods(), podsModule), step.count);
	},
} satisfies Partial<WebActions>;
