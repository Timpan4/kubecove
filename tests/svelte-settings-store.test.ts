import { afterEach, describe, expect, test } from "bun:test";
import { get } from "svelte/store";
import { type SettingsState, useSettingsState } from "../src/lib/settings";
import {
	getSettingsSnapshot,
	settingsStore,
} from "../src/lib/settings-store";

afterEach(() => {
	useSettingsState.getState().setShowUsageFooter(false);
	useSettingsState.getState().setShowUnavailableGitOpsProviders(false);
});

describe("svelte settings store", () => {
	test("mirrors shared settings through a Svelte readable store", () => {
		expect(get(settingsStore).showUsageFooter).toBe(false);

		useSettingsState.getState().setShowUsageFooter(true);

		expect(get(settingsStore).showUsageFooter).toBe(true);
		expect(getSettingsSnapshot().showUsageFooter).toBe(true);
	});

	test("updates Svelte subscribers when shared settings change", () => {
		const values: boolean[] = [];
		const unsubscribe = settingsStore.subscribe((settings) => {
			values.push(settings.showUnavailableGitOpsProviders);
		});

		useSettingsState.getState().setShowUnavailableGitOpsProviders(true);
		unsubscribe();

		expect(values).toEqual([false, true]);
	});

	/** Runs `check` with one browser storage that every loaded tab shares. */
	async function withTabs(
		check: (tabs: {
			values: Map<string, string>;
			fill: (full: boolean) => void;
			load: (tab: string) => Promise<typeof useSettingsState>;
			sync: () => void;
			saved: () => Partial<SettingsState>;
		}) => Promise<void>,
	) {
		const values = new Map<string, string>();
		let full = false;
		const localStorage = {
			getItem: (key: string) => values.get(key) ?? null,
			setItem: (key: string, value: string) => {
				if (full) throw new Error("QuotaExceededError");
				values.set(key, value);
			},
			removeItem: (key: string) => values.delete(key),
		};
		const listeners: ((event: { key: string }) => void)[] = [];
		const previous = Object.getOwnPropertyDescriptor(globalThis, "window");
		Object.defineProperty(globalThis, "window", {
			configurable: true,
			value: { localStorage, addEventListener: (_: string, listener: (event: { key: string }) => void) => listeners.push(listener) },
		});
		try {
			await check({
				values,
				fill: (next) => { full = next; },
				// Each query loads the module again, as each browser tab does.
				load: async (tab) => (await import(`../src/lib/settings?tab=${tab}`)).useSettingsState,
				sync: () => { for (const listener of listeners) listener({ key: "kubecove-settings" }); },
				saved: () => JSON.parse(values.get("kubecove-settings") ?? "").state,
			});
		} finally {
			if (previous) Object.defineProperty(globalThis, "window", previous);
			else Reflect.deleteProperty(globalThis, "window");
		}
	}

	test("two tabs keep each other's settings and Argo CD profiles", () =>
		withTabs(async ({ values, fill, load, sync, saved }) => {
			const tabA = await load("a");
			const tabB = await load("b");
			const profile = (id: string) => ({ id, endpoint: { kind: "externalHttps" as const, url: `https://${id}.test` }, rememberCredential: false });

			tabA.getState().updateArgoProfiles((stored) => [...stored, profile("one")]);
			tabB.getState().setShowUsageFooter(true);
			tabB.getState().updateArgoProfiles((stored) => [...stored, profile("two")]);
			sync();

			expect(tabA.getState().argoProfiles.map(({ id }) => id)).toEqual(["one", "two"]);
			expect(tabA.getState().showUsageFooter).toBe(true);

			// Live session settings stay as this tab loaded them, but its saves keep the other tab's choice.
			const keep = "keepLiveSessionsOnWorkspaceSwitch";
			tabA.getState().setKeepLiveSessionsOnWorkspaceSwitch(true);
			sync();
			expect(tabB.getState()[keep]).toBe(false);
			tabB.getState().setAutoStartSavedPortForwards(true);
			expect(saved()).toMatchObject({ [keep]: true, autoStartSavedPortForwards: true });
			expect(saved()).not.toHaveProperty("storedHeldSettings");
			expect(tabB.getState()).toMatchObject({ [keep]: false, autoStartSavedPortForwards: true });
			expect((await load("c")).getState()).toMatchObject({ [keep]: true, autoStartSavedPortForwards: true });

			fill(true);
			expect(() => tabB.getState().setAutoStartSavedPortForwards(false)).toThrow();
			expect(tabB.getState().autoStartSavedPortForwards).toBe(true);
			expect(() => tabA.getState().setShowUsageFooter(false)).toThrow();
			expect(tabA.getState().showUsageFooter).toBe(true);

			fill(false);
			values.set("kubecove-settings", "{");
			tabA.getState().setShowExactTimestamps(true);
			expect(saved().argoProfiles).toHaveLength(2);
		}));

	const strict = { skipChangeReview: false, allowYamlForceConflicts: false, redactSecrets: true };
	const relaxed = { skipChangeReview: true, allowYamlForceConflicts: true, redactSecrets: false };
	function choose(tab: typeof useSettingsState, choice: typeof strict) {
		tab.getState().setSkipChangeReview(choice.skipChangeReview);
		tab.getState().setAllowYamlForceConflicts(choice.allowYamlForceConflicts);
		tab.getState().setRedactSecrets(choice.redactSecrets);
	}

	test("a safeguard that another tab turns off stays on here until a reload", () =>
		withTabs(async ({ load, sync, saved }) => {
			const tabA = await load("off-a");
			const tabB = await load("off-b");
			choose(tabA, relaxed);
			sync();
			expect(tabB.getState()).toMatchObject(strict);

			tabB.getState().setShowUsageFooter(true);
			expect(tabB.getState()).toMatchObject(strict);
			expect(saved()).toMatchObject(relaxed);
			expect((await load("off-reloaded")).getState()).toMatchObject(relaxed);
		}));

	test("a safeguard that another tab turns on applies here at once", () =>
		withTabs(async ({ load, sync, saved }) => {
			choose(await load("on-a"), relaxed);
			const tabB = await load("on-b");
			expect(tabB.getState()).toMatchObject(relaxed);
			choose(await load("on-c"), strict);
			sync();
			expect(tabB.getState()).toMatchObject(strict);

			tabB.getState().setShowUsageFooter(true);
			expect(saved()).toMatchObject(strict);
		}));
});
