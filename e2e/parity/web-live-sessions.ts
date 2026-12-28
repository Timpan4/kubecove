import { escapeRegExp } from "./web-locators";
import type { WebActions } from "./web-action";
import { frames } from "./web-terminal";
import type { Page } from "playwright-core";

function forwardRows(page: Page, target: string) {
    const table = page.locator("table").filter({ has: page.getByRole("columnheader", { name: "Target", exact: true }) });
    return table.locator("tbody tr").or(page.locator("div.rounded-md.border.bg-background.p-3")).or(page.locator('[data-slot="popover-content"][data-state="open"] div.rounded-md.border.bg-background.p-2')).filter({ hasText: target });
}

function forwardAtPort(page: Page, local: string) {
	return page.getByText(`http://127.0.0.1:${local}`, { exact: true })
		.or(page.getByText(`https://127.0.0.1:${local}`, { exact: true }));
}

export const liveSessionActions = {
	async pickFormOption(page, step) {
		await page.getByRole("combobox", { name: `Choose ${step.label}`, exact: true }).click();
		await page.getByRole("option", { name: step.option, exact: true }).click();
	},
	async expectFormValue(page, step) {
		const value = await page.getByRole("textbox", { name: step.label, exact: true }).inputValue();
		if (value !== step.value) throw new Error(`${step.label} expected "${step.value}", got "${value}"`);
	},
	async expectSavedStart(page, step) {
		const button = page.getByRole("button", { name: "Start saved", exact: true }).and(page.locator("[data-start-saved]"));
		await button.waitFor();
		if ((await button.isEnabled()) !== step.enabled) throw new Error("Unexpected Start saved availability");
		const description = await button.getAttribute("aria-describedby");
		if (step.hint && (!description || (await page.locator(`[id="${description}"]`).innerText()) !== step.hint)) {
			throw new Error("Start saved is missing its explanation");
		}
		if (!step.hint && description) throw new Error("Stale Start saved description");
		if (step.hint) await page.getByText(step.hint, { exact: true }).waitFor();
		else if (await page.getByText("Save a Service forward to enable Start saved.", { exact: true }).count()) throw new Error("Stale Start saved hint");
	},
	async configurePreset(page, step) {
		for (const [label, value] of [["label", step.label], ["cluster context", step.context], ["namespace", step.namespace], ["Service name", step.service], ["Service port", step.remote], ["local port", step.local]]) await page.getByRole("textbox", { name: `Saved forward ${label}`, exact: true }).fill(value ?? "");
	},
	async presetControl(page, step) {
		const rows = page.locator("table").filter({ has: page.getByRole("columnheader", { name: "Preset", exact: true }) }).locator("tbody tr").filter({ hasText: step.label ?? "" });
		if (step.operation === "add") await page.getByRole("button", { name: "Save forward", exact: true }).click();
		else if (step.operation === "save") {
			const edit = page.getByRole("button", { name: "Save changes", exact: true });
			if (await edit.isVisible()) await edit.click(); else await page.getByRole("button", { name: "Save forward", exact: true }).last().click();
		} else if (step.operation === "absent") await rows.waitFor({ state: "hidden" });
		else await rows.getByRole("button", { name: step.operation === "remove" ? "Delete" : step.operation === "edit" ? "Edit" : "Start", exact: true }).click();
	},
	async replaySessions(page, step) {
		await page.evaluate(`import('/src/lib/tauri-dev-mock-session-controls.ts').then(m => m.replaySessions(${JSON.stringify(step.script)}))`);
	},
	async confirmExecLeave(page, step) {
		await page.getByRole("button", { name: step.choice === "stay" ? "Stay" : "Stop and leave", exact: true }).click();
	},
	async requestLauncher(page) {
		await page.getByRole("button", { name: "Open workspaces", exact: true }).click();
	},
	async confirmSessionLeave(page, step) {
		const dialog = page.getByRole("dialog", { name: step.title, exact: true });
		await dialog.getByRole("button", { name: step.choice === "stay" ? "Stay" : "Stop and leave", exact: true }).click();
		await dialog.waitFor({ state: "hidden" });
	},
	async pickPodPort(page, step) {
		const picker = page.getByRole("group", { name: "Container TCP ports" });
		await picker.waitFor();
		const options = await picker.getByRole("button").allTextContents();
		if (JSON.stringify(options.map((text) => text.trim())) !== JSON.stringify(step.options)) {
			throw new Error(`Unexpected container ports: ${options.join(", ")}`);
		}
		const choice = picker.getByRole("button", { name: step.label, exact: true });
		await choice.click();
		await choice.and(picker.getByRole("button", { pressed: true })).waitFor();
		await page.getByRole("textbox", { name: "Local port", exact: true }).fill(step.local);
	},
	async expectForwardError(page, step) {
		await page.getByRole("alert").getByText(step.message, { exact: true }).waitFor();
	},
	async expectForwardBrowser(page, step) {
		const open = page.getByRole("button", { name: "Open in Browser", exact: true });
		if (!step.url) {
			await open.waitFor({ state: "hidden" });
			return;
		}
		await page.getByText(step.url, { exact: true }).waitFor();
		await page.getByText("This forward listens on the server.", { exact: true }).waitFor();
		if (!(await open.isDisabled())) throw new Error("Cannot open a server listener on the browser host");
	},
	async configureForward(page, step) {
		const form = page.getByRole("tabpanel", { name: "Forward" }).locator('[aria-busy="false"]').filter({ hasText: "Guarded port-forward" });
		const remote = form.getByRole("textbox", { name: /^(Pod|Service) port$/ });
		const picker = form.getByRole("combobox", { name: "Service port", exact: true });
		await remote.or(picker).waitFor();
		if (await remote.isVisible()) await remote.fill(step.remote);
		else {
			await picker.click();
			const port = escapeRegExp(step.remote);
			await page.getByRole("option", { name: new RegExp(`^(?:${port}|.*\\(${port}\\))$`) }).click();
		}
		await page.getByRole("textbox", { name: "Local port", exact: true }).fill(step.local);
	},
	async forwardControl(page, step) {
		if (step.operation === "start") await page.getByRole("button", { name: "Start", exact: true }).click();
		else if (step.operation === "tryStartWhileLoading") {
			const start = page.getByRole("button", { name: "Start", exact: true });
			if (!(await start.isDisabled())) throw new Error("Start enabled while Pod ports are loading");
		}
		else if (step.operation === "save") await page.getByRole("button", { name: "Save preset", exact: true }).click();
		else if (step.operation === "restore") await page.getByRole("button", { name: "Start saved", exact: true }).first().click();
		else {
			const rows = forwardRows(page, step.target ?? "");
			const row = step.local ? rows.filter({ has: forwardAtPort(page, step.local) }) : rows;
			await row.getByRole("button", { name: step.operation === "stop" ? /^Stop / : /^Reconnect / }).click();
		}
	},
	async expectForwardNotice(page, step) {
		const alerts = page.getByRole("tabpanel").locator('[data-slot="alert"]');
		const alert = alerts.filter({ has: page.locator('[data-slot="alert-title"]', { hasText: step.title }) }).filter({ hasText: step.text });
		await alert.waitFor();
		if (await alerts.and(page.locator(".text-destructive")).count()) throw new Error("Forward tab shows an error");
	},
	async expectForwardState(page, step) {
		const rows = forwardRows(page, step.target);
		if (step.count === 0) await rows.waitFor({ state: "hidden" });
		else {
			let row = rows.filter({ has: forwardAtPort(page, step.local) })
				.filter({ has: page.getByText(step.status, { exact: true }).filter({ visible: true }) });
			if (step.url) row = row.filter({ has: page.getByText(step.url, { exact: true }) });
			if (step.resolved) row = row.filter({ has: page.getByText(step.resolved, { exact: false }).filter({ visible: true }) });
			await page.locator("body")
				.filter({ has: rows.nth(step.count - 1), hasNot: rows.nth(step.count) })
				.filter({ has: row })
				.waitFor({ state: "attached" });
		}
	},
	async execControl(page, step) {
		if (step.operation === "stop") await page.getByRole("button", { name: "Stop session", exact: true }).click();
		else if (step.operation === "custom") {
			await page.getByRole("button", { name: /^(Other|New session)$/ }).click();
			await page.getByRole("button", { name: "Custom command…", exact: true }).click();
			await page.getByRole("combobox", { name: "Exec container", exact: true }).click();
			await page.getByRole("option", { name: step.container, exact: true }).click();
		}
		else if (step.operation === "arguments") await page.getByPlaceholder("/usr/bin/env\nprintenv", { exact: true }).fill(step.command ?? "");
		else if (step.operation === "shortcut") await page.getByPlaceholder("/usr/bin/env\nprintenv", { exact: true }).press("ControlOrMeta+Enter");
		else if (step.operation === "run") await page.getByRole("button", { name: `Run ${step.command} in ${step.container}`, exact: true }).click();
		else if (step.operation === "start") {
			const start = page.getByRole("button", { name: `Open ${step.command} in ${step.container}`, exact: true }).last();
			if (!(await start.isVisible())) await page.getByRole("button", { name: /^(Other|New session)$/ }).click();
			await start.click();
			// The menu fades out, and the next start must not take it for an open one.
			await page.getByRole("button", { name: "Custom command…", exact: true }).waitFor({ state: "hidden" });
		}
		else if (step.operation === "select") {
			const tab = page.getByRole("group", { name: "Dock tabs", exact: true }).locator("button[aria-pressed]").nth(step.tab ?? 0);
			const label = new RegExp(` · ${escapeRegExp(step.container ?? "")}, (?:running|stopped)$`);
			await tab.and(page.getByRole("button", { name: label })).click();
		}
		else if (step.operation === "close") {
			const close = page.getByRole("button", { name: /^Stop and close / });
			if (step.container) await close.and(page.getByRole("button", { name: new RegExp(` · ${escapeRegExp(step.container)}$`) })).click();
			else await close.click();
		}
		else {
			await page.locator(".xterm:visible .xterm-helper-textarea").focus();
			const parts = (step.data ?? "").split("\r");
			for (const [index, part] of parts.entries()) {
				if (part) await page.keyboard.type(part);
				if (index < parts.length - 1) await page.keyboard.press("Enter");
			}
		}
	},
	async expectExecState(page, step) {
		if (step.status === "closed") await page.getByRole("region", { name: "Session dock", exact: true }).waitFor({ state: "detached" });
		else {
			await page.getByRole("button", { name: new RegExp(`${escapeRegExp(step.command ?? "")} · ${escapeRegExp(step.container)}, ${escapeRegExp(step.status)}$`) }).first().waitFor();
			await page.locator(".xterm:visible .xterm-rows").getByText(step.contains, { exact: false }).first().waitFor();
			if (step.absent) await frames(page);
			if (step.absent && (await page.locator(".xterm:visible .xterm-rows").textContent())?.includes(step.absent)) throw new Error("Output leaked from another session");
		}
	},
	async expectPortForward(page, step) {
		await page.getByRole("cell").getByText(step.title, { exact: true }).waitFor();
	},
} satisfies Partial<WebActions>;
