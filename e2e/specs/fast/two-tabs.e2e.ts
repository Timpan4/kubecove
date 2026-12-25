import { join } from "node:path";
import { $, browser, expect } from "@wdio/globals";
import { beforeEach, describe, it } from "mocha";
import { SETTINGS_STORAGE_KEY, type SettingsState } from "../../../src/lib/settings";
import type { SavedPortForward, SavedWorkspace } from "../../../src/lib/workspace-model";

const WORKSPACE_STORAGE_KEY = "kubecove-workspaces";
// Long enough for a wrong reaction, such as a mock session start or stop, to finish.
const REACTION_MS = 700;

type StoredState = Partial<SettingsState> & { workspaces: SavedWorkspace[] };

async function stored(key: string): Promise<{ state: StoredState; version: number }> {
	return JSON.parse((await browser.execute((name) => localStorage.getItem(name), key)) ?? '{"state":{},"version":0}');
}

/** Saves as another tab does: a write from another document raises a real `storage` event in the app. */
async function saveInOtherTab(key: string, change: (state: StoredState) => void) {
	const content = await stored(key);
	change(content.state);
	await browser.execute((name, value) => {
		const other = document.body.appendChild(document.createElement("iframe"));
		other.contentWindow?.localStorage.setItem(name, value);
		other.remove();
	}, key, JSON.stringify(content));
}

/** The usage footer shows that this tab has read the settings another tab saved. */
async function saveSettingsInOtherTab(settings: Partial<SettingsState>) {
	await saveInOtherTab(SETTINGS_STORAGE_KEY, (state) => Object.assign(state, settings, { showUsageFooter: true }));
	await $("footer").waitForDisplayed();
	await browser.pause(REACTION_MS);
}

const forward: SavedPortForward = {
	id: "forward-1", clusterContext: "mock-dev", namespace: "payments", serviceName: "payments-api", servicePort: 80,
	createdAt: "2026-01-01T00:00:00.000Z", updatedAt: "2026-01-01T00:00:00.000Z", lastStatus: "idle",
};

/** The workspace is open and its overview has finished the first read of the resources. */
async function overviewLoaded() {
	await $("[data-overview-total]").waitForExist({ timeout: 20_000 });
}

async function setUp(settings: Partial<SettingsState>, portForwards: SavedPortForward[]) {
	const workspaces = await stored(WORKSPACE_STORAGE_KEY);
	workspaces.state.workspaces[0].portForwards = portForwards;
	await browser.execute((entries) => {
		for (const [key, value] of entries) localStorage.setItem(key, value);
	}, [
		[WORKSPACE_STORAGE_KEY, JSON.stringify(workspaces)],
		[SETTINGS_STORAGE_KEY, JSON.stringify({ state: settings, version: 0 })],
	]);
	await browser.refresh();
	await overviewLoaded();
}

/** Checks that the user can read the text without opening a detail or scrolling. */
async function expectShown(text: string, screenshot: string) {
	await expect($("body")).toHaveText(expect.stringContaining(text));
	const artifacts = process.env.KUBECOVE_E2E_ARTIFACTS;
	if (artifacts) await browser.saveScreenshot(join(artifacts, `${screenshot}.png`));
	await expect($(`[data-slot="alert-description"]*=${text}`)).toBeDisplayed({ withinViewport: true });
}

describe("a tab where nobody acts while another tab saves", () => {
	beforeEach(async () => {
		await browser.url("/");
		await browser.execute(() => localStorage.clear());
		await browser.refresh();
		await $("#workspace-name").setValue("Two Tabs");
		const create = await $("button=Create workspace");
		await create.waitForEnabled();
		await create.click();
		await overviewLoaded();
	});

	it("neither starts nor stops sessions when the live session settings change", async () => {
		await setUp({ keepLiveSessionsOnWorkspaceSwitch: true, autoStartSavedPortForwards: false }, [forward]);
		await saveSettingsInOtherTab({ keepLiveSessionsOnWorkspaceSwitch: false, autoStartSavedPortForwards: true });

		await expect($("body")).not.toHaveText(expect.stringContaining("Live sessions updated"));
		const [saved] = (await stored(WORKSPACE_STORAGE_KEY)).state.workspaces;
		expect(saved.portForwards).toEqual([forward]);
	});

	it("does not start the first forward that the other tab adds", async () => {
		await setUp({ autoStartSavedPortForwards: true }, []);
		await saveInOtherTab(WORKSPACE_STORAGE_KEY, (state) => {
			Object.assign(state.workspaces[0], { name: "Renamed elsewhere", portForwards: [forward] });
		});
		await $("h1=Renamed elsewhere").waitForDisplayed();
		await browser.pause(REACTION_MS);

		const [saved] = (await stored(WORKSPACE_STORAGE_KEY)).state.workspaces;
		expect(saved.portForwards).toEqual([forward]);
	});

	it("keeps an open YAML draft when another setting changes", async () => {
		await $("button=Open resources").click();
		await $('input[aria-label="Search resources"]').setValue("payments-api");
		await $('tr[data-resource-kind="Deployment"] button[aria-label="Open resource payments-api"]').click();
		await $('[role="tab"]=YAML').click();
		await $("button=Edit YAML").click();
		const editor = await $('.cm-content[contenteditable="true"]');
		await editor.waitForDisplayed();
		await browser.execute((content: HTMLElement) => {
			content.focus();
			const selection = getSelection();
			selection?.selectAllChildren(content);
			selection?.collapseToEnd();
			document.execCommand("insertText", false, "\n# my draft");
		}, editor);
		await expect(editor).toHaveText(expect.stringContaining("my draft"));

		await saveSettingsInOtherTab({ redactSecrets: false });

		await expect($('.cm-content[contenteditable="true"]')).toHaveText(expect.stringContaining("my draft"));
	});

	it("keeps a pin the overview has not read yet", async () => {
		await setUp({}, []);
		const pin = {
			kind: "resource", clusterContext: "mock-dev", namespace: "payments", resourceKind: "Deployment",
			apiVersion: "apps/v1", name: "created-just-now", lastOpenedAt: "2026-01-01T00:00:00.000Z",
		};
		await saveInOtherTab(WORKSPACE_STORAGE_KEY, (state) => {
			Object.assign(state.workspaces[0], { name: "Renamed elsewhere", entryPoints: { pinned: [pin], recent: [] } });
		});
		await $("h1=Renamed elsewhere").waitForDisplayed();
		await browser.pause(REACTION_MS);

		const [saved] = (await stored(WORKSPACE_STORAGE_KEY)).state.workspaces;
		expect(saved.entryPoints?.pinned).toMatchObject([{ name: "created-just-now" }]);
	});

	it("keeps a typed RBAC note when the other tab reviews the same entry", async () => {
		await $('button[aria-label="Open workspace navigation"]').click();
		await $('[data-slot="sheet-content"]').$('[role="treeitem"]*=RBAC').click();
		await $("button*=ServiceAccount/payments-api").click();
		const note = $('[aria-label="RBAC review note"]');
		await note.setValue("first note");
		await $("button=Mark expected").click();
		await browser.waitUntil(async () => (await stored(WORKSPACE_STORAGE_KEY)).state.workspaces[0].rbacReviews?.length === 1);
		await note.setValue("my unsaved note");

		await saveInOtherTab(WORKSPACE_STORAGE_KEY, (state) => {
			Object.assign(state.workspaces[0].rbacReviews?.[0] ?? {}, { disposition: "anomalous", note: "their note", reviewedAt: "2027-01-01T00:00:00.000Z" });
		});
		await $("[data-slot='badge']=Anomalous", { strict: false }).waitForExist();

		await expect(note).toHaveValue("my unsaved note");
	});

	it("says nothing about the scope when the other tab only pins a resource", async () => {
		await saveInOtherTab(WORKSPACE_STORAGE_KEY, ({ workspaces: [workspace] }) => {
			workspace.name = "Pinned elsewhere";
			workspace.entryPoints = { pinned: [], recent: [] };
		});
		await $("h1=Pinned elsewhere").waitForDisplayed();
		await expect($("body")).not.toHaveText(expect.stringContaining("Workspace changed in another tab"));
	});

	const deleted = "Not saved. Another tab or device deleted this workspace. Open or create another workspace to save it.";

	it("says in the port-forward tab why a preset was not saved", async () => {
		await $("button=Open resources").click();
		await $('input[aria-label="Search resources"]').setValue("payments-api");
		await $('tr[data-resource-kind="Service"] button[aria-label="Open resource payments-api"]').click();
		await $('[role="tab"]=Forward').click();
		const save = await $("button=Save preset");
		await save.waitForEnabled();
		await saveInOtherTab(WORKSPACE_STORAGE_KEY, (state) => { state.workspaces = []; });
		await save.click();
		await expectShown(deleted, "port-forward-tab-deleted");
	});

	async function fillForwardForm(context: string) {
		for (const [field, value] of [["cluster context", context], ["namespace", "payments"], ["Service name", "payments-api"], ["Service port", "81"]]) {
			await $(`[aria-label="Saved forward ${field}"]`).setValue(value);
			await browser.keys("Tab");
		}
	}

	it("says in Live Sessions why a new forward was not saved", async () => {
		await $('button[aria-label*="ive sessions"]').click();
		await $("button*=Manage").click();
		await $("button=Save forward").click();
		await fillForwardForm("mock-dev");
		await saveInOtherTab(WORKSPACE_STORAGE_KEY, (state) => { state.workspaces = []; });
		await $("button=Cancel").nextElement().click();
		await expectShown(deleted, "live-sessions-deleted");
	});

	it("keeps a forward that is edited to a context the other tab removed", async () => {
		await saveInOtherTab(WORKSPACE_STORAGE_KEY, ({ workspaces: [workspace] }) => {
			workspace.scope.clusterGroup = { id: "group", name: "Group", members: ["mock-dev", "docker-desktop"] };
		});
		await setUp({}, [forward]);
		await $('button[aria-label*="ive sessions"]').click();
		await $("button*=Manage").click();
		await $("button=Edit").click();
		await fillForwardForm("docker-desktop");
		await saveInOtherTab(WORKSPACE_STORAGE_KEY, ({ workspaces: [workspace] }) => { delete workspace.scope.clusterGroup; });
		await $("button=Save changes").click();

		await expectShown("Another tab or device removed the context docker-desktop from this workspace.", "live-sessions-context-removed");
		const [saved] = (await stored(WORKSPACE_STORAGE_KEY)).state.workspaces;
		expect(saved.portForwards).toEqual([forward]);
	});
});
