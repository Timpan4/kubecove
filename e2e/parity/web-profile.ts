import type { Page } from "playwright-core";
import type { WebActions } from "./web-action";

const profile = (page: Page) => page.locator("[data-resource-profile]");
const row = (page: Page, label: string) => profile(page).locator("dl > div")
	.filter({ has: page.locator("dt").getByText(label, { exact: true }) });

const entry = (page: Page, title: string) => page.getByRole("region", { name: "Resource profiles", exact: true }).getByRole("group", { name: title, exact: true });

export const profileActions = {
	async expectProfile(page, step) {
		await page.getByRole("region", { name: step.title, exact: true }).waitFor();
		if (step.text !== undefined) await profile(page).getByText(step.text, { exact: true }).waitFor();
	},
	async expectNoProfile(page) {
		// Nothing shows once the read settles, so the scenario holds and releases it, and this waits for the update after it.
		await page.waitForFunction(() => !window.__kubecoveTiming.pending("get_resource_profile", "mock-dev"));
		await page.evaluate(() => new Promise((resolve) => { setTimeout(() => requestAnimationFrame(resolve), 0); }));
		if (await profile(page).count()) throw new Error("A resource without a profile shows one");
	},
	async expectProfileRow(page, step) {
		let found = row(page, step.label);
		for (const text of [step.value, step.badge, step.warning, step.note]) {
			if (text !== undefined) found = found.filter({ has: page.locator("dd").getByText(text, { exact: true }) });
		}
		await found.waitFor();
		const badges = [step.badge, step.warning].filter((text) => text !== undefined);
		const shown = (await found.locator("[data-slot=badge]").allTextContents()).map((text) => text.trim());
		if (shown.length !== badges.length || shown.some((text, index) => text !== badges[index])) throw new Error(`${step.label} shows the states ${JSON.stringify(shown)}, expected ${JSON.stringify(badges)}`);
	},
	async expectNoProfileRow(page, step) {
		await row(page, step.label).waitFor({ state: "detached" });
	},
	async expectProfileTime(page, step) {
		const text = await row(page, step.label).locator("dd").innerText();
		const match = /^(\d{4}-\d{2}-\d{2}) (\d{2}:\d{2}) UTC([+-]\d{2}:\d{2})? \(.+\)$/.exec(text.trim());
		if (!match) throw new Error(`${step.label} is not a time with its zone: ${text}`);
		const shown = new Date(`${match[1]}T${match[2]}:00${match[3] ?? "Z"}`).toISOString();
		if (shown !== new Date(step.time).toISOString()) throw new Error(`${step.label} is ${shown}, expected ${step.time}`);
	},
	async openProfileObject(page, step) {
		await profile(page).getByRole("button", { name: `Open ${step.object}`, exact: true }).click();
	},
	async expectProfileNotOpenable(page, step) {
		await profile(page).getByText(step.object, { exact: true }).waitFor();
		if (await profile(page).getByRole("button", { name: `Open ${step.object}`, exact: true }).count()) throw new Error(`${step.object} can be opened`);
	},
	async expectProfileFits(page) {
		const clipped = await profile(page).evaluate((section) => {
			const limit = section.getBoundingClientRect().right + 0.5;
			return [section, ...section.querySelectorAll<HTMLElement>("p, dt, dd, span, button")]
				.filter((element) => element.getBoundingClientRect().right > limit || (getComputedStyle(element).display !== "inline" && element.scrollWidth > element.clientWidth + 1))
				.map((element) => element.textContent?.trim().slice(0, 80));
		});
		if (clipped.length) throw new Error(`Profile text does not fit: ${clipped.join(" | ")}`);
	},
	async refreshProfile(page) {
		await profile(page).getByRole("button", { name: /^Refresh / }).click();
	},
	async configureProfiles(page, step) {
		await page.evaluate(`import('/src/lib/tauri-dev-mock-resource-profiles.ts').then(m => m.configureProfiles(${JSON.stringify(step.removedCrd ?? null)}))`);
	},
	async checkProfile(page, step) {
		await entry(page, step.profile).getByRole("button", { name: `Check ${step.profile}`, exact: true }).click();
	},
	async expectProfileSupport(page, step) {
		await entry(page, step.profile).locator("[data-profile-support]")
			.filter({ has: page.locator("[data-slot=badge]").getByText(step.support, { exact: true }) })
			.getByText(step.text, { exact: true }).waitFor();
	},
	async expectProfileRead(page, step) {
		let found = entry(page, step.profile).getByRole("listitem")
			.filter({ has: page.getByText(step.permission, { exact: true }) })
			.filter({ has: page.locator("[data-slot=badge]").getByText(step.state, { exact: true }) });
		if (step.note !== undefined) found = found.filter({ has: page.getByText(step.note, { exact: true }) });
		await found.waitFor();
	},
} satisfies Partial<WebActions>;
