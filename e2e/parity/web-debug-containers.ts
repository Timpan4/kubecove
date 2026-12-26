import type { Locator, Page } from "playwright-core";
import type { WebActions } from "./web-action";

const region = (page: Page) => page.getByRole("tabpanel").getByRole("region", { name: "Debug containers", exact: true });
const row = (page: Page, name: string) => region(page).getByRole("group", { name, exact: true });
const setup = (page: Page) => page.getByRole("dialog", { name: "Debug container", exact: true });
const review = (page: Page) => page.getByRole("dialog", { name: /^Review debug container for / });
const field = (page: Page, name: string) => setup(page).getByRole("combobox", { name, exact: true });

function expectSame(what: string, shown: string[], expected: string[]) {
	if (JSON.stringify(shown) !== JSON.stringify(expected)) throw new Error(`${what} shows ${JSON.stringify(shown)}`);
}

/** The text shows without scrolling, because it has to be read before the next click. */
async function expectInView(message: Locator) {
	await message.waitFor();
	const shown = await message.evaluate((element) => {
		const { left, width, top, bottom } = element.getBoundingClientRect();
		return [top + 1, bottom - 1].every((y) => element.contains(document.elementFromPoint(left + width / 2, y)));
	});
	if (!shown) throw new Error(`${await message.textContent()} is out of view`);
}

async function pick(page: Page, name: string, label: string) {
	await field(page, name).click();
	await page.getByRole("option").filter({ has: page.locator("[data-option]").getByText(label, { exact: true }) }).click();
	await page.getByRole("listbox").waitFor({ state: "detached" });
	await field(page, name).getByText(label, { exact: true }).waitFor();
}

export const debugContainersActions = {
	async configureDebugContainers(page, step) {
		await page.evaluate(`import('/src/lib/tauri-dev-mock-debug-containers.ts').then(m => m.configureDebugContainers(${JSON.stringify(step.state)}))`);
	},
	async expectDebugSubmissions(page, step) {
		const sent = await page.evaluate("import('/src/lib/tauri-dev-mock-debug-containers.ts').then(m => m.debugContainerSubmissions())");
		if (sent !== step.count) throw new Error(`Kubernetes received ${String(sent)} debug containers, expected ${step.count}`);
	},
	async expectDebugReads(page, step) {
		const reads = await page.evaluate("import('/src/lib/tauri-dev-mock-debug-containers.ts').then(m => m.debugContainerReads())");
		if (reads !== step.count) throw new Error(`The debug state was read ${String(reads)} times, expected ${step.count}`);
	},
	async openDebugContainer(page) {
		await page.getByRole("tabpanel").getByRole("button", { name: "Debug container…", exact: true }).click();
		await setup(page).waitFor();
	},
	async expectDebugSetup(page, step) {
		await setup(page).getByRole("button", { name: "Review", exact: true, disabled: !step.enabled }).waitFor();
		if (step.targetHint) await setup(page).getByText(step.targetHint, { exact: true }).waitFor();
		if (step.reason) await expectInView(setup(page).getByText(step.reason, { exact: true }));
		for (const [name, value] of [["Image", step.image], ["Target container", step.target], ["Shell", step.shell], ["Security profile", step.profile]] as const) {
			if (value) await field(page, name).getByText(value, { exact: true }).waitFor();
		}
		if (step.images) {
			await field(page, "Image").click();
			const options = page.getByRole("option").locator("[data-option]");
			await options.first().waitFor();
			expectSame("Image", await options.allTextContents(), [...step.images, "Other image…"]);
			await page.keyboard.press("Escape");
			await page.getByRole("listbox").waitFor({ state: "detached" });
			await setup(page).waitFor();
		}
	},
	async setDebugOptions(page, step) {
		if (step.image) await pick(page, "Image", step.image);
		if (step.customImage) {
			await pick(page, "Image", "Other image…");
			await setup(page).getByRole("textbox", { name: "Image reference", exact: true }).fill(step.customImage);
		}
		if (step.target) await pick(page, "Target container", step.target);
		if (step.shell) await pick(page, "Shell", step.shell);
		if (step.profile) await pick(page, "Security profile", step.profile);
	},
	async reviewDebugContainer(page) {
		await setup(page).getByRole("button", { name: "Review", exact: true }).click();
		await review(page).waitFor();
	},
	async expectDebugReview(page, step) {
		const dialog = page.getByRole("dialog", { name: step.title, exact: true });
		await dialog.getByText(step.effect, { exact: true }).waitFor();
		await dialog.getByText(`Context: ${step.context}`, { exact: true }).waitFor();
		await expectInView(dialog.getByText(step.persistence, { exact: true }));
	},
	async expectDebugReviewSection(page, step) {
		const section = review(page).getByRole("group", { name: step.section, exact: true });
		await section.waitFor();
		const lines = await section.locator("li, dl > div").evaluateAll((items) => items.map((item) => {
			const label = item.querySelector("dt")?.textContent?.trim();
			const value = (item.querySelector("dd") ?? item).textContent?.trim() ?? "";
			return label ? `${label}: ${value}` : value;
		}));
		expectSame(step.section, lines, step.lines);
	},
	async expectDebugError(page, step) {
		await expectInView(page.getByRole("dialog").getByRole("alert").getByText(step.text, { exact: true }));
		if (step.text.includes("The Pod was replaced.") || step.text.includes("Admission refused")) {
			if (await page.getByRole("dialog").getByRole("button", { name: /^(Retry|Review again)$/ }).count()) throw new Error("A refused request offers a retry");
		}
		if (step.text.includes("Admission refused")) await page.getByText("Check the admission policy with your cluster administrator before trying again.", { exact: true }).waitFor();
	},
	async submitDebugReview(page) {
		// Escape before the answer must not hide a refusal, and a second click must not send again.
		await review(page).getByRole("button", { name: "Add debug container", exact: true }).evaluate(async (button: HTMLElement) => {
			button.click();
			button.click();
			await Promise.resolve();
			document.body.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
		});
	},
	async cancelDebugReview(page) {
		await review(page).getByRole("button", { name: "Cancel", exact: true }).click();
		await page.getByRole("dialog").waitFor({ state: "detached" });
	},
	async reviewDebugAgain(page) {
		await review(page).getByRole("button", { name: "Review again", exact: true }).click();
	},
	async expectDebugSubmission(page, step) {
		await page.getByRole("dialog").waitFor({ state: "detached" });
		const answer = region(page).getByRole("status");
		await answer.getByText(step.title, { exact: true }).waitFor();
		await answer.getByText(step.message, { exact: true }).waitFor();
		// The dialog can be opened from the Exec tab, so the focus has to follow the result.
		await region(page).getByRole("button", { name: "Debug container…", exact: true }).and(page.locator(":focus")).waitFor();
	},
	async checkDebugContainer(page) {
		await region(page).getByRole("button", { name: "Check again", exact: true }).click();
	},
	async expectDebugContainer(page, step) {
		await row(page, step.name).getByText(step.status, { exact: true }).waitFor();
		await row(page, step.name).getByRole("button", { name: `Attach to ${step.name}`, exact: true, disabled: !step.attach }).waitFor();
		if (step.facts) await row(page, step.name).getByText(step.facts, { exact: true }).waitFor();
		if (step.status === "ImagePullBackOff") await row(page, step.name).getByText("Check the image name and registry access. To use another image, add a new debug container.", { exact: true }).waitFor();
		if (step.message) await row(page, step.name).getByText(step.message, { exact: true }).waitFor();
	},
	async expectDebugContainerMissing(page, step) {
		await region(page).getByRole("status").getByText(step.text, { exact: true }).waitFor();
		if (await region(page).getByText(/may or may not be in the Pod/).count()) throw new Error("The stale lost-answer warning is still shown");
		if (await row(page, step.name).count()) throw new Error(`${step.name} is listed although the Pod does not have it`);
	},
	async attachDebugContainer(page, step) {
		await row(page, step.name).getByRole("button", { name: `Attach to ${step.name}`, exact: true }).click();
	},
} satisfies Partial<WebActions>;
