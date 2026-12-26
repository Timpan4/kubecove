import type { WebActions } from "./web-action";
import type { Locator, Page } from "playwright-core";
import { tabTo } from "./web-keyboard";

/** Waits until what changed before this call has been painted. xterm draws its buffer on the next frame. */
export const frames = (page: Page) => page.evaluate(() => new Promise<void>((resolve) => requestAnimationFrame(() => requestAnimationFrame(() => resolve()))));

/** The rows' box and one cell's size, as xterm's DOM renderer lays them out. */
async function geometry(terminal: Locator) {
    const bounds = await terminal.locator(".xterm-screen").boundingBox();
    const row = await terminal.locator(".xterm-rows > div").first().boundingBox();
    // xterm sizes the screen to whole cells. Its width-cache spans repeat one
    // monospace character, the first in the regular font.
    const measured = await terminal.locator(".xterm-char-measure-element").first().evaluate((element) => element.getBoundingClientRect().width / (element.textContent?.length || 1));
    if (!bounds || !row || !measured) throw new Error("Terminal cell geometry unavailable");
    const width = bounds.width / Math.round(bounds.width / measured);
    const rows = await terminal.locator(".xterm-rows > div").count();
    return { bounds, width, height: row.height, rows, at: (r: number, c: number) => ({ x: bounds.x + (c + 0.1) * width, y: bounds.y + (r + 0.5) * row.height }) };
}

function visibleTerminal(page: Page) {
	return page.locator(".xterm:visible");
}

export const terminalActions = {
	async terminalFit(page, step) {
		await page.setViewportSize({ width: step.width, height: step.height });
		await frames(page);
	},
	async terminalOutput(page, step) {
		await page.evaluate(`import('/src/lib/tauri-dev-mock-session-controls.ts').then(m => { for (const session of m.listMockExecs()) { if (session.container === ${JSON.stringify(step.container)}) m.mockExecInput(session.id, ${JSON.stringify(step.data)}); } })`);
		// Flush xterm's asynchronous write queue through its rendered rows.
		await frames(page);
	},
	async terminalSelect(page, step) {
		const terminal = visibleTerminal(page);
		const cells = await geometry(terminal);
		const from = cells.at(step.row, step.col);
		if (step.word) await page.mouse.dblclick(from.x, from.y);
		else if (step.line) await page.mouse.click(from.x, from.y, { clickCount: 3 });
		else {
			if (step.alt) await page.keyboard.down("Alt");
			await page.mouse.move(from.x, from.y);
			await page.mouse.down();
			const to = cells.at(step.endRow, step.endCol);
			await page.mouse.move(to.x, to.y);
			await page.mouse.up();
			if (step.alt) await page.keyboard.up("Alt");
		}
		// xterm focuses its textarea in the next frame, which would close a menu opened before it.
		await frames(page);
	},
	async terminalDragOutside(page, step) {
		const terminal = visibleTerminal(page);
		const cells = await geometry(terminal);
		const from = cells.at(step.row, step.col);
		const viewport = page.viewportSize();
		if (!viewport) throw new Error("No page viewport");
		// xterm scrolls faster up to 50 px past the rows. Stay inside the page so the
		// browser still delivers the moves.
		const top = cells.bounds.y;
		const bottom = top + cells.rows * cells.height;
		const room = step.edge === "below" ? viewport.height - 1 - bottom : top - 1;
		if (room < 1) throw new Error(`No room ${step.edge} the terminal rows`);
		const distance = Math.min(50, room);
		await page.mouse.move(from.x, from.y);
		await page.mouse.down();
		await page.mouse.move(from.x, step.edge === "below" ? bottom + distance : top - distance);
	},
	async terminalRelease(page) {
		// `ms` advances the desktop's test clock. xterm's drag scroll runs on a real interval, so wait
		// until its rows stop moving: near the window's edge it scrolls only one row per tick.
		const rows = visibleTerminal(page).locator(".xterm-rows");
		const deadline = Date.now() + 30_000;
		let shown = "";
		for (let quiet = 0; quiet < 10 && Date.now() < deadline;) {
			await page.waitForTimeout(100);
			const now = await rows.innerText();
			quiet = now === shown ? quiet + 1 : 0;
			shown = now;
		}
		await page.mouse.up();
		await frames(page);
	},
	async terminalCopy(page, step) {
		const terminal = visibleTerminal(page);
		// Exercise xterm's real copy listener without touching OS clipboard.
		const copied = await terminal.evaluate((element) => {
			const clipboardData = new DataTransfer();
			element.dispatchEvent(new ClipboardEvent("copy", { bubbles: true, cancelable: true, clipboardData }));
			return clipboardData.getData("text/plain");
		});
		if (copied !== step.text) throw new Error(`Terminal copied ${JSON.stringify(copied)}, expected ${JSON.stringify(step.text)}`);
	},
	async terminalPaste(page, step) {
		const terminal = visibleTerminal(page);
		await terminal.locator("textarea").evaluate((element, text) => {
			const clipboardData = new DataTransfer();
			clipboardData.setData("text/plain", text);
			element.dispatchEvent(new ClipboardEvent("paste", { bubbles: true, cancelable: true, clipboardData }));
		}, step.text);
	},
	async terminalPrimaryPaste(page, step) {
		const terminal = visibleTerminal(page);
		if (process.platform !== "linux") throw new Error("Primary selection paste is Linux-only");
		// xterm's onLinuxMouseSelection selects the mouse selection in its textarea;
		// WebKitGTK owns that selection as PRIMARY.
		const primary = await terminal.locator("textarea").evaluate((element: HTMLTextAreaElement) => element.value.slice(element.selectionStart, element.selectionEnd));
		if (primary !== step.text) throw new Error(`Primary selection is ${JSON.stringify(primary)}, expected ${JSON.stringify(step.text)}`);
		const box = await terminal.locator(".xterm-screen").boundingBox();
		if (!box) throw new Error("Terminal screen unavailable");
		// xterm's auxclick handler moves and focuses its textarea, and the engine pastes
		// PRIMARY there on release: headless Chromium from its in-memory selection,
		// WebKitGTK through PasteGlobalSelection.
		await page.mouse.click(box.x + box.width / 2, box.y + box.height / 2, { button: "middle" });
		// Native paste and xterm's echo can take more than two frames. The original
		// selection already contains this text, so wait for it on the cursor row.
		await terminal.locator(".xterm-rows > div:has(.xterm-cursor)")
			.filter({ hasText: step.text }).waitFor({ state: "visible", timeout: 5000 });
	},
	async terminalFocus(page, step) {
		const terminal = visibleTerminal(page);
		if (step.key) await tabTo(page, terminal.locator("textarea"));
		else if (step.focused) await terminal.locator(".xterm-screen").click();
		else await terminal.locator("textarea").evaluate((element: HTMLTextAreaElement) => element.blur());
		await frames(page);
	},
	async terminalKey(page, step) {
		await page.keyboard.press(step.key);
		await frames(page);
	},
	async terminalRightClick(page, step) {
		const terminal = visibleTerminal(page);
		const cells = await geometry(terminal);
		const at = cells.at(step.row, step.col);
		// xterm skips a right press while text is selected, so the selection survives for the browser's context menu.
		await page.mouse.click(at.x, at.y, { button: "right" });
		await frames(page);
	},
	async expectTerminalCursor(page, step) {
		const terminal = visibleTerminal(page);
		const cells = await geometry(terminal);
		await page.waitForFunction(({ expected, row, col, left, width }) => {
			const cursor = [...document.querySelectorAll(".xterm .xterm-rows .xterm-cursor")].find((element) => element.getClientRects().length > 0);
			if (!cursor) return false;
			const has = (name: string) => cursor.classList.contains(`xterm-cursor-${name}`);
			const cursorStyle = ["outline", "bar", "underline", "block"].find(has);
			const paint = `${cursorStyle}${has("blink") ? " blink" : ""}`;
			const line = cursor.closest(".xterm-rows > div");
			const at = Array.prototype.indexOf.call(line?.parentElement?.children ?? [], line);
			const x = Math.round((cursor.getBoundingClientRect().left - left) / width);
			return paint === expected && (row == null || at === row) && (col == null || x === col);
		}, { expected: step.cursor, row: step.row, col: step.col, left: cells.bounds.x, width: cells.width });
	},
	async terminalScroll(page, step) {
		const terminal = visibleTerminal(page);
		// xterm 6 scrolls its buffer from wheel input, not from viewport scrollTop.
		const cells = await geometry(terminal);
		await page.mouse.move(cells.bounds.x + cells.bounds.width / 2, cells.bounds.y + cells.bounds.height / 2);
		// One wheel event per row: xterm limits how far one event scrolls.
		for (let row = 0; row < step.rows; row++) await page.mouse.wheel(0, -cells.height);
		await frames(page);
	},
} satisfies Partial<WebActions>;
