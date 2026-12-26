import type { Locator, Page } from "playwright-core";
import { waitFor } from "../../.agents/skills/verify-kubecove/scripts/processes";
import { SECTION_TITLES } from "../../src/features/resource-detail/details-composition";
import type { WebActions } from "./web-action";
import { tabTo } from "./web-keyboard";

const TITLES = new Map<string, string>([
	...Object.entries(SECTION_TITLES), ["incident", "Incident summary"],
	["capacity", "Capacity"], ["metricHistory", "Metric history"], ["workloadCost", "Workload cost"],
	["debugContainers", "Debug containers"], ["containerFiles", "Container files"],
]);

const section = (page: Page, title: string) => {
	const id = [...TITLES].find(([, shown]) => shown === title)?.[0];
	if (!id) throw new Error(`No Details section is called ${title}`);
	return page.locator(`[data-details-section="${id}"]`);
};

async function use(page: Page, control: Locator, via: "pointer" | "keyboard") {
	if (via === "pointer") return control.click();
	await tabTo(page, control);
	await page.keyboard.press("Enter");
}

/** Each shown section by the name of its wrapper or of the landmark inside it, with the text a reader sees. `innerText` leaves out closed evidence. */
async function shown(page: Page): Promise<{ title: string; text: string }[]> {
	const sections = await page.locator("[data-details-section]").evaluateAll((elements) => elements
		.filter((element): element is HTMLElement => element instanceof HTMLElement && element.offsetHeight > 0)
		.sort((left, right) => left.getBoundingClientRect().top - right.getBoundingClientRect().top)
		// biome-ignore lint/performance/useDomNodeTextContent: textContent would include the closed evidence a reader does not see.
		.map((element) => ({ title: element.ariaLabel || element.querySelector("section, [role=region]")?.ariaLabel || `unnamed ${element.dataset.detailsSection}`, text: element.innerText })));
	return sections;
}

export const detailsCompositionActions = {
	async expectSections(page, step) {
		let titles: string[] = [];
		await waitFor("Details sections", async () => {
			titles = (await shown(page)).map(({ title }) => title);
			return titles.join() === step.sections.join();
		}).catch(() => { throw new Error(`Details shows ${titles.join(", ")}, expected ${step.sections.join(", ")}`); });
	},
	async openEvidence(page, step) {
		const summary = section(page, step.section).locator("summary").filter({ hasText: /^Evidence$/ });
		await use(page, summary, step.via);
	},
	async expectStatedOnce(page, step) {
		await section(page, step.section).getByText(step.text).filter({ visible: true }).first().waitFor();
		const stating = (await shown(page)).flatMap(({ title, text }) => Array<string>(text.split(step.text).length - 1).fill(title));
		if (stating.join() !== step.section) throw new Error(`${stating.join(", ")} state ${step.text}`);
	},
	async expectSectionText(page, step) {
		await section(page, step.section).getByText(step.text).filter({ visible: true }).first().waitFor();
	},
	async expectSectionOmits(page, step) {
		const own = (await shown(page)).find(({ title }) => title === step.section);
		if (!own) throw new Error(`${step.section} is not shown`);
		if (own.text.includes(step.text)) throw new Error(`${step.section} repeats ${step.text}`);
	},
	async followSectionLink(page, step) {
		const link = section(page, step.section).locator("p", { hasText: step.text }).getByRole("button", { name: `Show ${step.target}`, exact: true });
		await use(page, link.first(), step.via);
		await waitFor("focus on the linked section", () => section(page, step.target).evaluate((element) => element === document.activeElement));
		const outline = await section(page, step.target).evaluate((element) => {
			const { outlineStyle, outlineWidth, outlineColor } = getComputedStyle(element);
			const transparent = /^transparent$|^rgba\(.*,\s*0(?:\.0+)?\)$|\/\s*0(?:\.0+)?%?\)$/.test(outlineColor);
			return outlineStyle !== "none" && parseFloat(outlineWidth) > 0 && !transparent;
		});
		if (step.via === "keyboard" && !outline) throw new Error(`${step.target} does not show the keyboard focus`);
		const shifted = await section(page, step.target).evaluate((element) => {
			for (let parent = element.parentElement; parent; parent = parent.parentElement) {
				if (parent.scrollTop > 0 && !/auto|scroll/.test(getComputedStyle(parent).overflowY)) return parent.className || parent.tagName;
			}
			return null;
		});
		if (shifted !== null) throw new Error(`The link also scrolled the layout: ${shifted}`);
	},
	async expectSectionAtTop(page, step) {
		await waitFor(`${step.section} at the top of the panel`, () => section(page, step.section).evaluate((element) => {
			let scroller = element.parentElement;
			while (scroller && !(scroller.scrollHeight > scroller.clientHeight && /auto|scroll/.test(getComputedStyle(scroller).overflowY))) scroller = scroller.parentElement;
			const distance = element.getBoundingClientRect().top - (scroller?.getBoundingClientRect().top ?? 0);
			return Math.abs(distance) <= 16;
		}));
	},
	async expectPreviousLogs(page) {
		const logs = page.getByRole("tabpanel", { name: "Logs", exact: true });
		await logs.getByRole("button", { name: "Previous container", exact: true, pressed: true }).waitFor();
		// The mock returns this line only when the request asks for the previous run.
		await logs.getByText("previous instance terminated").first().waitFor();
	},
} satisfies Partial<WebActions>;
