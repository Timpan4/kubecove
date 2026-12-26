import type { Page } from "playwright-core";

export async function expectDetailScroll(page: Page, view: "events" | "timeline") {
    const selector = view === "events"
        ? 'input[aria-label="Filter resource events"]'
        : 'section[aria-label="Incident timeline"]';
    const anchor = page.locator(selector);
    const geometry = await anchor.evaluate(element => {
        let viewport = element.parentElement;
        while (viewport && !["auto", "scroll"].includes(getComputedStyle(viewport).overflowY)) {
            viewport = viewport.parentElement;
        }
        if (!viewport || viewport.scrollHeight <= viewport.clientHeight) {
            throw new Error("Detail pane has no scrollable overflow");
        }
        if (viewport.scrollTop !== 0) throw new Error("The new tab inherited another panel’s scroll offset");
        const bounds = viewport.getBoundingClientRect();
        return { x: bounds.x + bounds.width / 2, y: bounds.y + bounds.height / 2,
            top: bounds.top, bottom: bounds.top + viewport.clientHeight, height: viewport.clientHeight, before: element.getBoundingClientRect().top };
    });
    await page.mouse.move(geometry.x, geometry.y);
    await page.mouse.wheel(0, geometry.height * (view === "timeline" ? 3 : 1));
    await page.waitForFunction(({ selector, before, view, height }) => {
        const element = document.querySelector(selector);
        if (!element) return false;
        const moved = before - element.getBoundingClientRect().top;
        if (view === "events") return moved > 0;
        if (moved <= 2 * height) return false;
        return Array.from(element.querySelectorAll('summary [title^="Overflow event "]')).some(entry => {
            const rect = entry.getBoundingClientRect();
            return entry.contains(document.elementFromPoint(rect.x + rect.width / 2, rect.y + rect.height / 2));
        });
    }, { selector, view, before: geometry.before, height: geometry.height });
    const checkTab = async () => {
        const tab = page.getByRole("tab", { name: view === "events" ? "Events" : "Details", exact: true, selected: true });
        if (!await tab.evaluate(el => {
            const rect = el.getBoundingClientRect();
            return el.contains(document.elementFromPoint(rect.x + rect.width / 2, rect.y + rect.height / 2));
        })) throw new Error("Scrolling moved the active tab out of reach");
    };
    await checkTab();
    if (view === "timeline") {
        const identity = page.getByText("Identity", { exact: true });
        const step = geometry.height * 0.75;
        const limit = await anchor.evaluate((el, step) => Math.ceil(el.getBoundingClientRect().height / step) + 10, step);
        for (let i = 0; i <= limit; i++) {
            if (await identity.evaluate((el, { top, bottom }) => {
                const rect = el.getBoundingClientRect();
                const y = rect.top + rect.height / 2;
                return y >= top && y < bottom && el.contains(document.elementFromPoint(rect.x + rect.width / 2, y));
            }, geometry)) return checkTab();
            if (i === limit) break;
            const before = await anchor.evaluate(el => el.getBoundingClientRect().top);
            await page.mouse.wheel(0, step);
            await page.waitForFunction(({ selector, before }) => {
                const el = document.querySelector(selector);
                return el && el.getBoundingClientRect().top < before;
            }, { selector, before }, { timeout: 2000 });
        }
        throw new Error("Wheel scrolling did not reach Identity after the timeline");
    }
}

export async function expectResourceEvent(
    page: Page,
    expected: { index: number; reason: string; message: string },
) {
    const row = page.getByText(expected.message, { exact: true }).first()
        .locator("xpath=ancestor::article[@data-event-row and time[@datetime]][1]");
    await row.getByText(expected.reason, { exact: true }).waitFor();
    const index = await row.evaluate(element => {
        const siblings = element.parentElement?.children;
        if (!siblings) throw new Error("Event list missing");
        return Array.from(siblings).indexOf(element);
    });
    if (index !== expected.index) {
        throw new Error(`Expected event at ${expected.index}, found ${index}`);
    }
}
