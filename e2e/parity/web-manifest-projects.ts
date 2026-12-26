import { rmSync } from "node:fs";
import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import type { Locator, Page } from "playwright-core";
import { mockPickedProject } from "../../src/lib/tauri-dev-mock-manifest-projects";
import type { WebActions } from "./web-action";

const region = (page: Page, name: string) => page.getByRole("region", { name, exact: true });
const owner = (page: Page) => region(page, "Change source");
const editor = (page: Page, path: string) => page.getByRole("textbox", { name: `Source of ${path}`, exact: true });
const button = (scope: Page | Locator, name: string) => scope.getByRole("button", { name, exact: true });

const labels = (rows: Locator) => rows.evaluateAll((items) => items.map((item) => item.getAttribute("aria-label") ?? ""));
const texts = async (rows: Locator) => (await rows.allTextContents()).map((text) => text.replace(/\s+/g, " ").trim());

async function expectRows(what: string, rows: Locator, expected: readonly string[], read: (rows: Locator) => Promise<string[]>) {
	if (expected.length) await rows.nth(expected.length - 1).waitFor();
	const shown = await read(rows);
	if (JSON.stringify(shown) !== JSON.stringify(expected)) throw new Error(`${what} shows ${JSON.stringify(shown)}`);
}

async function openFile(page: Page, path: string) {
	await button(region(page, "Project files"), path).click();
	await editor(page, path).waitFor();
}

/** The folder that each page opened. The page reads it again, so it stays until the page closes. */
const folders = new WeakMap<Page, string>();
function folder(page: Page): string {
	const root = folders.get(page);
	if (!root) throw new Error("No manifest project is open");
	return root;
}

/** Picks an option by the path in it. The plain manifests have no path. */
async function choose(page: Page, picker: string, path: string) {
	await page.getByRole("combobox", { name: picker, exact: true }).click();
	const options = page.getByRole("option");
	await (path ? options.filter({ hasText: path }) : options.filter({ hasText: /^\s*Manifests\s*$/ })).first().click();
}

/** Web driver actions. Offline manifest projects and Kustomize rendering (ADR 0047). */
export const manifestProjectsActions = {
	async configureManifestProjects(page, { state }) {
		await page.evaluate(`import('/src/lib/tauri-dev-mock-manifest-projects.ts').then(m => m.configureManifestProjects(${JSON.stringify(state)}))`);
	},
	async openManifestProject(page) {
		// Only a real folder gives the browser the relative paths that the page reads.
		const parent = await mkdtemp(join(tmpdir(), "kubecove-manifests-"));
		page.once("close", () => rmSync(parent, { recursive: true, force: true }));
		const root = join(parent, mockPickedProject.label);
		folders.set(page, root);
		const skipped = mockPickedProject.skipped.map(({ path }) => ({ path, content: "" }));
		for (const { path, content } of [...mockPickedProject.files, ...skipped]) {
			const target = join(root, path);
			await mkdir(dirname(target), { recursive: true });
			await writeFile(target, content);
		}
		const chooser = page.waitForEvent("filechooser");
		await button(page, "Open folder").click();
		await (await chooser).setFiles(root);
		await region(page, "Rendered objects").waitFor();
	},
	async closeManifestProject(page, { discard }) {
		await button(page, "Close project").click();
		if (discard) await button(page.getByRole("dialog"), "Close and discard").click();
		await button(page, "Open folder").waitFor();
	},
	async selectManifestEntry(page, { path }) {
		await choose(page, "Entry", path);
	},
	async expectManifestObjects(page, { objects }) {
		const list = region(page, "Rendered objects");
		await list.getByText("Offline preview. The cluster has not checked these objects.", { exact: true }).waitFor();
		if (objects[0]) await list.getByRole("listitem", { name: objects[0], exact: true }).waitFor();
		await expectRows("Rendered objects", list.getByRole("listitem"), objects, labels);
	},
	async expectManifestDiagnostic(page, { code, path, line }) {
		await region(page, "Project diagnostics").locator(`[data-code="${code}"]`).getByText(`${path}:${line}`, { exact: true }).first().waitFor();
	},
	async checkManifestSchemas(page) {
		await button(page, "Check schemas").click();
	},
	async expectManifestSchemas(page, { text }) {
		await page.locator("[data-schema-state]").getByText(text).waitFor();
	},
	async openManifestOrigin(page, { path, line }) {
		await button(region(page, "Project diagnostics").or(region(page, "Rendered objects")), `${path}:${line}`).first().click();
	},
	async expectManifestSource(page, { path, line }) {
		await editor(page, path).waitFor();
		const marked = region(page, "Source").locator("[data-source-line]");
		await marked.waitFor();
		// The gutter numbers the visible lines, so the marked line is found by its height.
		const lineShown = () => marked.evaluate((element) => {
			const { top } = element.getBoundingClientRect();
			const numbers = [...(element.closest(".cm-editor")?.querySelectorAll(".cm-lineNumbers .cm-gutterElement") ?? [])];
			return numbers.find((number) => number.textContent && Math.abs(number.getBoundingClientRect().top - top) < 2 && number.getBoundingClientRect().height > 0)?.textContent;
		});
		// The editor scrolls and draws its gutter over a few frames.
		const deadline = Date.now() + 5_000;
		let shown = await lineShown();
		while (shown !== String(line) && Date.now() < deadline) {
			await page.waitForTimeout(50);
			shown = await lineShown();
		}
		if (shown !== String(line)) throw new Error(`${path} marks line ${shown}, expected ${line}`);
	},
	async expectManifestReaders(page, { path, readers }) {
		await openFile(page, path);
		await expectRows(`Readers of ${path}`, region(page, "Source").getByRole("list", { name: "Read by", exact: true }).getByRole("listitem"),
			readers.map((reader) => `Read by: ${reader}`), texts);
	},
	async editManifestSource(page, { path, text }) {
		await openFile(page, path);
		await editor(page, path).fill(text);
	},
	async expectManifestDraft(page, { path, text }) {
		await editor(page, path).getByText(text, { exact: true }).waitFor();
		await button(region(page, "Project files"), path).getByText("Changed", { exact: true }).waitFor();
	},
	async previewManifestDraft(page) {
		await button(region(page, "Source"), "Preview draft").click();
	},
	async openManifestFile(page, { path }) {
		await openFile(page, path);
	},
	async expectManifestText(page, { path, text, editable, without }) {
		await editor(page, path).and(page.locator(`[contenteditable="${editable}"]`)).locator(".cm-line").getByText(text, { exact: true }).waitFor();
		const hidden = await region(page, "Source").getByText("Secret values are hidden.", { exact: true }).count();
		if (hidden !== (editable ? 0 : 1)) throw new Error(`${path} ${editable ? "says" : "does not say"} that values are hidden`);
		if (without && (await page.locator("body").innerText()).includes(without)) throw new Error(`The page shows ${without}`);
	},
	async showManifestValues(page) {
		await button(region(page, "Source"), "Show values and edit").click();
	},
	async changeManifestFile(page, { path, text }) {
		await writeFile(join(folder(page), path), text);
	},
	async loseManifestFile(page, { path }) {
		await rm(join(folder(page), path));
	},
	async reloadManifestFiles(page) {
		const chooser = page.waitForEvent("filechooser");
		await button(page, "Reload files").click();
		await (await chooser).setFiles(folder(page));
	},
	async expectManifestFilesNotice(page, { state, path }) {
		const notice = page.locator(`[data-files-notice="${state}"]`);
		await (path ? notice.filter({ hasText: path }) : notice).waitFor();
		if (state === "failed") await notice.filter({ hasText: "Showing the last readable preview." }).filter({ hasText: "Reload files" }).waitFor();
	},
	async compareManifestEntry(page, { path }) {
		await choose(page, "Compare with", path);
		await button(region(page, "Entry comparison"), "Compare").click();
	},
	async expectManifestComparison(page, { rows }) {
		const comparison = region(page, "Entry comparison");
		if (rows[0]) await comparison.getByRole("listitem").first().waitFor();
		// An entry row names its object. A values row is the field with both values.
		await expectRows("The comparison", comparison.locator("ul:not(li ul) > li"), rows, rows[0]?.includes("→") || rows[0]?.includes("hidden") ? texts : labels);
	},
	async compareManifestWithCluster(page, { kind, name }) {
		const row = region(page, "Rendered objects").getByRole("listitem", { name: new RegExp(`^${kind} (?:[^/]+/)?${name}$`) });
		await button(row, "Compare with cluster").click();
	},
	async expectManifestPart(page, { part, state, reason }) {
		const column = region(page, "Cluster comparison").getByRole("group", { name: part, exact: true });
		await column.and(page.locator(`[data-part-state="${state}"]`)).waitFor();
		if (reason) await column.getByText(reason, { exact: true }).waitFor();
		const documents = await column.locator("pre").count();
		if (documents !== (state === "available" ? 1 : 0)) throw new Error(`${part} is ${state} and shows ${documents} manifests`);
	},
	async expectManifestVerdict(page, { text }) {
		await region(page, "Cluster comparison").getByRole("status").getByText(text, { exact: true }).waitFor();
	},
	async expectManifestPlan(page, { enabled, reason }) {
		await page.getByRole("button", { name: "Review plan", exact: true, disabled: !enabled }).waitFor();
		if (reason) await page.locator("[data-plan-blocked]").getByText(reason).waitFor();
	},
	async reviewManifestPlan(page) {
		await button(page, "Review plan").click();
	},
	async expectManifestPlanReview(page) {
		await page.getByRole("dialog", { name: "Review manifests", exact: true }).waitFor();
	},
	async expectNoManifestPlanReview(page) {
		if (await page.getByRole("dialog").count()) throw new Error("A review is open");
	},
	async openManifestOwner(page) {
		await button(page, "Change source").click();
	},
	async closeManifestOwner(page) {
		await button(owner(page), "Close change source").click();
	},
	async expectManifestOwner(page, { decision, count }) {
		await owner(page).locator(`[data-owner-decision="${decision}"]`).waitFor();
		const shown = await owner(page).getByRole("list", { name: "Possible sources", exact: true }).locator("> li").count();
		if (shown !== count) throw new Error(`Change source shows ${shown} candidates, expected ${count}`);
	},
	async expectManifestCandidate(page, { name }) {
		await owner(page).getByRole("listitem", { name, exact: true }).getByRole("listitem").first().waitFor();
	},
	async expectManifestRoute(page, { route, enabled, reason }) {
		const row = owner(page).getByRole("listitem", { name: route, exact: true });
		await row.getByRole("button", { name: route, exact: true, disabled: !enabled }).waitFor();
		if (reason) await row.getByText(reason, { exact: true }).waitFor();
	},
	async openManifestRoute(page, { route }) {
		await button(owner(page), route).click();
	},
} satisfies Partial<WebActions>;
