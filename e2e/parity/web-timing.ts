import type { WebActions } from "./web-action";
import { waitFor } from "../../.agents/skills/verify-kubecove/scripts/processes";

declare global {
    interface Window { __kubecoveTiming: import("../../src/lib/tauri-dev-mock-timing").MockTiming; }
    interface Window { paritySettingsMocks: typeof import("../../src/lib/settings-integration-mocks"); }
}

export const timingActions = {
	async expectTopologyDenied(page) {
		await page.getByRole("alert").getByText("KubeCove does not have permission for this", { exact: true }).waitFor();
	},
	async expectWatchStart(page, step) {
		const started = () => page.evaluate<{ resourceVersion?: string } | null>(`import('/src/lib/tauri-dev-mock-live.ts').then(m => m.lastWatchStart(${JSON.stringify(step.kind)}))`);
		await waitFor(`${step.kind} watch start`, async () => (await started()) !== null);
		const version = (await started())?.resourceVersion ?? null;
		if (version !== step.resourceVersion) throw new Error(`${step.kind} watch started at ${version}, expected ${step.resourceVersion}`);
	},
	async mockTiming(page, step, scenarioSteps) {
		await page.evaluate("import('/src/lib/tauri-dev-mock-timing.ts').then(m => { globalThis.__kubecoveTiming = m.mockTiming; })");
		if ((step.control.operation === "fail" || step.control.operation === "failOnce") && scenarioSteps.some((candidate) => candidate.action === "mockTiming" && candidate.control.operation === "expectNoRetry" && candidate.control.command === step.control.command && candidate.control.context === step.control.context)) {
			try {
				await page.clock.pauseAt(await page.evaluate(() => Date.now()));
			} catch (error) {
				// Playwright pauses before rejecting a stale timestamp, so the second read cannot drift.
				if (!String(error).includes("Cannot fast-forward to the past")) throw error;
				await page.clock.pauseAt(await page.evaluate(() => Date.now()));
			}
		}
		if (step.control.operation === "expectNoRetry") {
			// TanStack's defaultRetryDelay starts at 1000 ms. Later polls are separate reads.
			await page.clock.runFor(1000);
		}
		if (step.control.operation === "expectNoError") {
			if (await page.getByText("Scripted read:", { exact: false }).count()) throw new Error("Read error shown while retry is pending");
		}
		if (step.control.operation === "expectPending") {
			await waitFor("pending mock read", async () => page.evaluate((control) => window.__kubecoveTiming.pending(control.command, control.context, control.namespace), step.control));
		}
		if (step.control.operation === "expectRequests") {
			await waitFor("mock request count", async () => page.evaluate((control) => window.__kubecoveTiming.requestCount(control.command, control.context) === control.count, step.control));
		}
		await page.evaluate(`import('/src/lib/tauri-dev-mock-timing.ts').then(m => m.mockTiming.control(${JSON.stringify(step.control)}))`);
		if (step.control.operation === "release" && step.control.command === "list_port_forwards") {
			// Complete the released inventory and its promise continuations before checking the next dialog.
			await page.waitForFunction(control => !window.__kubecoveTiming.pending(control.command, control.context), step.control);
			await page.evaluate(() => new Promise<void>(resolve => requestAnimationFrame(() => resolve())));
		}
		if (step.control.operation === "expectNoRetry") await page.clock.resume();
	},
} satisfies Partial<WebActions>;
