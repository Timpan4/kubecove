import type { WebActions } from "./web-action";

/** The workspace's bottom session dock (`src/features/session-dock/SessionDock.svelte`). */
export const sessionDockActions = {
	async dockControl(page, step) {
		const dock = page.getByRole("region", { name: "Session dock", exact: true });
		const separator = dock.getByRole("separator", { name: "Resize session dock", exact: true });
		if (step.operation === "collapse") await dock.getByRole("button", { name: "Collapse session dock", exact: true }).click();
		else if (step.operation === "expand") await dock.getByRole("button", { name: "Expand session dock", exact: true }).click();
		else if (step.operation === "switchFocus") await page.keyboard.press("Control+F6");
		else if (step.operation === "openLogs") await page.getByRole("tabpanel", { name: "Logs", exact: true }).getByRole("button", { name: "Open in dock", exact: true }).click();
		else if (step.operation === "showLogs") await page.getByRole("tabpanel", { name: "Logs", exact: true }).getByRole("button", { name: "Show in dock", exact: true }).click();
		else if (step.operation === "anotherLogs") await page.getByRole("tabpanel", { name: "Logs", exact: true }).getByRole("button", { name: "Open another stream", exact: true }).click();
		else if (step.operation === "reconnectLogs") await dock.getByRole("button", { name: "Reconnect logs", exact: true }).click();
		else if (step.operation === "scrollTabs") {
			await dock.getByRole("group", { name: "Dock tabs", exact: true }).hover();
			await page.mouse.wheel(0, step.to === "start" ? -2000 : 2000);
		}
		else if (step.operation === "key") {
			await separator.focus();
			await page.keyboard.press(step.key ?? "");
		} else {
			const box = await separator.boundingBox();
			const area = await dock.boundingBox();
			const viewport = page.viewportSize();
			if (!box || !area || !viewport || step.size === undefined) throw new Error("Session dock splitter unavailable");
			const x = box.x + box.width / 2;
			await page.mouse.move(x, box.y + box.height / 2);
			await page.mouse.down();
			await page.mouse.move(x, area.y + area.height - (step.size / 100) * viewport.height);
			await page.mouse.up();
		}
	},
	async expectDockLogs(page, step) {
		await page.waitForFunction(({ lines, contains }) => {
			const logs = document.querySelector('[data-dock-logs="active"]');
			const status = logs?.querySelector("[data-log-status]")?.textContent ?? "";
			if (!status.includes(`· ${lines} line${lines === 1 ? "" : "s"}`)) return false;
			return contains === undefined || (logs?.querySelector("[data-log-viewport]")?.textContent ?? "").includes(contains);
		}, step).catch(async (error) => {
			const text = await page.locator('[data-dock-logs="active"]').allTextContents();
			throw new Error(`Docked logs do not match ${JSON.stringify(step)}: ${text.join().slice(-400)}; ${String(error)}`);
		});
	},
	async expectDock(page, step) {
		await page.waitForFunction((step) => {
			const dock = document.querySelector('section[aria-label="Session dock"]');
			if (step.tabs.length === 0) return dock === null;
			if (!dock) return false;
			const tabs = [...dock.querySelectorAll("[data-dock-tab]")].map((tab) => tab.getAttribute("aria-label"));
			if (JSON.stringify(tabs) !== JSON.stringify(step.tabs)) return false;
			// The dock and its terminal stay inside the window, whatever its size.
			const box = dock.getBoundingClientRect();
			// The app's 2px loading bar pushes the whole shell down while it is mounted.
			if (box.top < 0 || box.left < 0 || box.bottom > innerHeight + 2 || box.right > innerWidth) return false;
			const collapsed = dock.querySelector('[aria-label="Expand session dock"]') !== null;
			if (step.collapsed !== undefined && collapsed !== step.collapsed) return false;
			if (step.size !== undefined) {
				if (dock.querySelector('[role="separator"]')?.getAttribute("aria-valuenow") !== String(step.size)) return false;
				if (Math.abs(box.height - Math.max(160, (step.size / 100) * innerHeight)) > 1) return false;
			}
			if (step.note !== undefined && dock.querySelector('[role="status"]')?.textContent?.trim() !== step.note) return false;
			if (step.restart !== undefined && (dock.querySelector('[title="Restart session"], [title="Reconnect logs"]') !== null) !== step.restart) return false;
			if (step.visibleTab !== undefined) {
				const strip = dock.querySelector('[aria-label="Dock tabs"]')?.getBoundingClientRect();
				const tab = dock.querySelectorAll("[data-dock-tab]")[step.visibleTab]?.parentElement?.getBoundingClientRect();
				if (!strip || !tab || tab.left < strip.left - 1 || tab.right > strip.right + 1) return false;
			}
			const focused = document.activeElement;
			if (step.focus === "terminal" && !focused?.matches(".xterm-helper-textarea")) return false;
			if (step.focus === "tab" && !focused?.matches('[data-dock-tab][aria-pressed="true"]')) return false;
			return true;
		}, step).catch(async (error) => {
			const labels = await page.locator("[data-dock-tab]").evaluateAll((tabs) => tabs.map((tab) => tab.getAttribute("aria-label")));
			const box = await page.getByRole("region", { name: "Session dock", exact: true }).boundingBox().catch(() => null);
			throw new Error(`Session dock does not match ${JSON.stringify(step)}; tabs ${JSON.stringify(labels)}, box ${JSON.stringify(box)}: ${String(error)}`);
		});
	},
} satisfies Partial<WebActions>;
