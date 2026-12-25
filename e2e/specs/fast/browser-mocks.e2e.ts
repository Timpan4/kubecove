import { $, browser, expect } from "@wdio/globals";
import { beforeEach, describe, it } from "mocha";

async function revealGitOpsDetails(name: string) {
	const selector = `button[aria-label="Open details for Application ${name} in argocd"]`;
	await browser.waitUntil(() => browser.execute(async (selector: string) => {
		for (const direction of [1, -1]) {
			while (!document.querySelector(selector)) {
				const viewport = document.querySelector("[data-virtual-row]")?.closest(".overflow-y-auto, .overflow-auto");
				if (!(viewport instanceof HTMLElement)) return false;
				const before = viewport.scrollTop;
				viewport.scrollTop += direction * viewport.clientHeight;
				await new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
				if (viewport.scrollTop === before) break;
			}
			const target = document.querySelector(selector);
			if (target) {
				target.scrollIntoView({ block: "center", inline: "nearest" });
				return true;
			}
		}
		return false;
	}, selector));
	return $(selector);
}

describe("browser mock inspection", () => {
	beforeEach(async () => {
		await browser.url("/");
		await browser.execute(() => localStorage.clear());
		await browser.refresh();
		await $("#workspace-name").setValue("Fast Mock Lab");
		const create = await $("button=Create workspace");
		await create.waitForEnabled();
		await create.click();
	});

	it("shows deterministic mock context and resources", async () => {
		await expect(browser).toHaveTitle(expect.stringContaining("KubeCove"));
		await expect($("body")).toHaveText(expect.stringContaining("mock-dev"));
		await $("button=Open resources").click();
		await expect($("body")).toHaveText(expect.stringContaining("payments-api"));
	});

	it("refreshes the current resource view without clearing its search", async () => {
		await $("button=Open resources").click();
		const search = await $('input[aria-label="Search resources"]');
		await search.setValue("payments-api");
		await $('button[aria-label="Live updates and refresh options"]').click();
		const refresh = await $("button=Refresh (clear cache)");
		await refresh.waitForEnabled();
		await refresh.click();
		await $("button=Refresh (clear cache)").waitForEnabled();
		await expect($("body")).not.toHaveText(expect.stringContaining("Refresh failed:"));
		await browser.keys("Escape");
		await expect(search).toHaveValue("payments-api");
		await expect($("body")).toHaveText(expect.stringContaining("payments-api"));
	});

	it("opens resource details from row cells and keeps row controls independent", async () => {
		await $("button=Open resources").click();
		const name = "payments-api-7d9c9b7f8d-k2r9p";
		const rowSelector = `tr:has(button[aria-label="Open resource ${name}"])`;
		const closeSelector = 'button[aria-label="Close resource details"]';
		const cellCount = await $(rowSelector).$$("td").length;
		expect(cellCount).toBeGreaterThan(1);
		const nameButton = await $(rowSelector).$('button[aria-label^="Open resource "]');
		const suffixLayout = await browser.execute((button: HTMLElement) => {
			const [prefix, suffix] = Array.from(button.children);
			if (!prefix || !suffix) {
				throw new Error("Expected separate prefix and suffix elements in the resource name button");
			}
			const box = suffix.getBoundingClientRect();
			return {
				truncated: prefix.scrollWidth > prefix.clientWidth && getComputedStyle(prefix).textOverflow === "ellipsis",
				suffix: suffix.textContent,
				fits: suffix.scrollWidth <= suffix.clientWidth && box.right <= button.getBoundingClientRect().right + 1,
			};
		}, nameButton);
		expect(suffixLayout).toEqual({ truncated: true, suffix: "-k2r9p", fits: true });

		let selectCells = 0;
		for (let index = 0; index < cellCount; index++) {
			const cell = await $(rowSelector).$(`td:nth-child(${index + 1})`);
			// Scroll the nested viewports directly and keep the cell below sticky headers.
			await browser.execute((element: HTMLElement) => element.scrollIntoView({ block: "end", inline: "center" }), cell);
			const { height } = await cell.getSize();
			await cell.click({ y: 4 - Math.floor(height / 2) });
			// A click beside the checkbox must not open the row.
			if ((await cell.getAttribute("data-row-select")) !== null) {
				await expect($(rowSelector)).not.toHaveAttribute("data-resource-selected", "true");
				await expect($(closeSelector)).not.toExist();
				selectCells++;
				continue;
			}
			await expect($(closeSelector)).toBeDisplayed();
			await expect($(rowSelector)).toHaveAttribute("data-resource-selected", "true");
			await $(closeSelector).click();
		}
		expect(selectCells).toBe(1);

		const row = await $(rowSelector);
		const checkbox = row.$(`button[aria-label="Select Pod ${name}"]`);
		await checkbox.click();
		await expect(checkbox).toHaveAttribute("aria-checked", "true");
		await expect($(closeSelector)).not.toExist();
		await checkbox.click();
		await expect(checkbox).toHaveAttribute("aria-checked", "false");
		await row.$(`button[aria-label="Copy resource name: ${name}"]`).click();
		await expect($(closeSelector)).not.toExist();
		await $('button[aria-label="Dismiss copy notification"]').click();
		await row.$("button=Needs attention").click();
		await expect($(closeSelector)).not.toExist();
		await row.$(`button[aria-label="Pin Pod ${name}"]`).click();
		await expect($(closeSelector)).not.toExist();
		await expect(row.$(`button[aria-label="Unpin Pod ${name}"]`)).toBeDisplayed();
		await row.$(`button[aria-label="Unpin Pod ${name}"]`).click();

		for (const key of ["Enter", "Space"]) {
			const open = await $(rowSelector).$(`button[aria-label="Open resource ${name}"]`);
			await browser.execute((element: HTMLElement) => element.focus(), open);
			await browser.keys(key);
			await expect($(closeSelector)).toBeDisplayed();
			await $(closeSelector).click();
		}
	});

	it("keeps RBAC summary actions visible at compact and wide sizes", async () => {
		const originalSize = await browser.getWindowSize();

		try {
			await $('button[aria-label="Open workspace navigation"]').click();
			const navigation = await $('[data-slot="sheet-content"]');
			await navigation.$('[role="treeitem"]*=RBAC').click();
			const refresh = await $("button=Refresh");
			const investigate = await $("button=Investigate identity");

			for (const [width, height] of [
				[1026, 752],
				[1440, 900],
			] as const) {
				await browser.sendCommandAndGetResult("Emulation.setDeviceMetricsOverride", {
					width,
					height,
					deviceScaleFactor: 1,
					mobile: false,
				});
				await expect(refresh).toBeDisplayed();
				await expect(investigate).toBeDisplayed();

				const layout = await browser.execute(
					(refreshButton: HTMLElement, investigateButton: HTMLElement) => {
						const actions = investigateButton.parentElement;
						const summary = actions?.parentElement;
						const summaryBounds = summary?.getBoundingClientRect();
						const viewport = {
							width: document.documentElement.clientWidth,
							height: document.documentElement.clientHeight,
						};
						const insideViewport = (element: HTMLElement) => {
							const bounds = element.getBoundingClientRect();
							return bounds.left >= 0 && bounds.right <= viewport.width && bounds.top >= 0 && bounds.bottom <= viewport.height;
						};
						const metricCells = ["Identities", "Roles", "Bindings", "High", "Unknown"].map((label) =>
							Array.from(summary?.querySelectorAll("p") ?? []).find((element) => element.textContent?.trim() === label)?.parentElement,
						);
						const investigateBounds = investigateButton.getBoundingClientRect();
						return {
							metricsVisible: metricCells.every(
								(cell) =>
									cell &&
									insideViewport(cell) &&
									cell.getBoundingClientRect().left >= (summaryBounds?.left ?? 1) &&
									cell.getBoundingClientRect().right <= (summaryBounds?.right ?? 0),
							),
							refreshInsideViewport: insideViewport(refreshButton),
							investigateInsideViewport: insideViewport(investigateButton),
							summaryContainsActions: investigateBounds.right <= (summaryBounds?.right ?? 0),
							summaryHasNoHorizontalOverflow: (summary?.scrollWidth ?? 1) <= (summary?.clientWidth ?? 0),
						};
					},
					refresh,
					investigate,
				);

				expect(layout).toEqual({
					metricsVisible: true,
					refreshInsideViewport: true,
					investigateInsideViewport: true,
					summaryContainsActions: true,
					summaryHasNoHorizontalOverflow: true,
				});

				for (const action of [refresh, investigate]) {
					await browser.keys("Tab");
					const focus = await browser.execute((element: HTMLElement) => {
						element.focus();
						return {
							active: document.activeElement === element,
							focusVisible: element.matches(":focus-visible"),
							boxShadow: getComputedStyle(element).boxShadow,
						};
					}, action);
					expect(focus.active).toBe(true);
					expect(focus.focusVisible).toBe(true);
					expect(focus.boxShadow).not.toBe("none");
				}
			}
		} finally {
			await browser.sendCommandAndGetResult("Emulation.clearDeviceMetricsOverride", {});
			await browser.setWindowSize(originalSize.width, originalSize.height);
		}
	});

	it("adapts shared layouts at compact and wide sizes", async () => {
		const originalSize = await browser.getWindowSize();

		try {
			await browser.setWindowSize(1026, 752);

			const clusterSelect = await $("#cluster-select");
			await clusterSelect.waitForDisplayed();
			const compactScope = await browser.execute((select: HTMLElement) => {
				const label = document.getElementById("cluster-select-label");
				const header = select.closest("header");
				const selectBounds = select.getBoundingClientRect();
				const headerBounds = header?.getBoundingClientRect();
				return {
					fullValue: select.getAttribute("title"),
					insideHeader:
						selectBounds.left >= (headerBounds?.left ?? 1) &&
						selectBounds.right <= (headerBounds?.right ?? 0),
					labelVisuallyHidden: label?.getBoundingClientRect().width === 1,
				};
			}, clusterSelect);
			expect(compactScope).toEqual({
				fullValue: "mock-dev",
				insideHeader: true,
				labelVisuallyHidden: true,
			});

			await $('button[aria-label="Open settings"]').click();
			const settingsNav = await $('nav[aria-label="Settings sections"]');
			await settingsNav.waitForDisplayed();
			const compactSettings = await browser.execute((nav: HTMLElement) => {
				const aside = nav.parentElement;
				const content = aside?.nextElementSibling;
				const asideBounds = aside?.getBoundingClientRect();
				const contentBounds = content?.getBoundingClientRect();
				return {
					navigationAboveContent:
						(asideBounds?.bottom ?? 1) <= (contentBounds?.top ?? 0),
				};
			}, settingsNav);
			expect(compactSettings.navigationAboveContent).toBe(true);

			await browser.setWindowSize(1440, 900);
			const wideSettings = await browser.execute((nav: HTMLElement) => {
				const aside = nav.parentElement;
				const layout = aside?.parentElement;
				const content = aside?.nextElementSibling;
				const asideBounds = aside?.getBoundingClientRect();
				const layoutBounds = layout?.getBoundingClientRect();
				const contentBounds = content?.getBoundingClientRect();
				return {
					contentWidth: contentBounds?.width ?? Number.POSITIVE_INFINITY,
					layoutWidth: layoutBounds?.width ?? 0,
					navigationBesideContent:
						(asideBounds?.right ?? 1) <= (contentBounds?.left ?? 0),
				};
			}, settingsNav);
			expect(wideSettings.navigationBesideContent).toBe(true);
			expect(wideSettings.layoutWidth).toBeGreaterThan(1024);
			expect(wideSettings.contentWidth).toBeLessThanOrEqual(1024);

			await $("button=Back to app").click();
			// The compact list fits at 1026px. Use the tablet viewport to exercise horizontal scrolling.
			await browser.setWindowSize(768, 752);
			await $('button[aria-label="Open workspace navigation"]').click();
			const navigation = await $('[data-slot="sheet-content"]');
			await navigation.$('[role="treeitem"]*=GitOps').click();
			const list = await $("button=List");
			await list.waitForDisplayed();
			await list.click();
			const details = await revealGitOpsDetails("platform-argocd");
			await details.waitForDisplayed();
			const compactActions = await browser.execute((button: HTMLElement) => {
				const scroller = button.closest(".overflow-x-auto");
				const scrollerBounds = scroller?.getBoundingClientRect();
				const actions = Array.from(button.parentElement?.querySelectorAll("button") ?? []).filter((action) => action.getClientRects().length > 0);
				return {
					insideScroller: actions.every((action) => {
						const bounds = action.getBoundingClientRect();
						return (
							bounds.left >= (scrollerBounds?.left ?? 1) &&
							bounds.right <= (scrollerBounds?.right ?? 0)
						);
					}),
					scrollLeft: scroller?.scrollLeft ?? -1,
				};
			}, details);
			expect(compactActions).toEqual({ insideScroller: true, scrollLeft: 0 });

			await browser.execute((button: HTMLElement) => {
				const scroller = button.closest(".overflow-x-auto");
				if (scroller) scroller.scrollLeft = 200;
			}, details);
			await details.moveTo();
			const scrolledActions = await browser.execute((button: HTMLElement) => {
				const scroller = button.closest(".overflow-x-auto");
				const scrollerBounds = scroller?.getBoundingClientRect();
				const actionArea = button.parentElement;
				const actions = Array.from(actionArea?.querySelectorAll("button") ?? []).filter((action) => action.getClientRects().length > 0);
				const canvas = document.createElement("canvas");
				canvas.width = 1;
				canvas.height = 1;
				const context = canvas.getContext("2d");
				if (context && actionArea) {
					context.fillStyle = getComputedStyle(actionArea).backgroundColor;
					context.fillRect(0, 0, 1, 1);
				}
				return {
					insideScroller: actions.every((action) => {
						const bounds = action.getBoundingClientRect();
						return (
							bounds.left >= (scrollerBounds?.left ?? 1) &&
							bounds.right <= (scrollerBounds?.right ?? 0)
						);
					}),
					opaqueHover: context?.getImageData(0, 0, 1, 1).data[3] === 255,
					scrollLeft: scroller?.scrollLeft ?? 0,
				};
			}, details);
			expect(scrolledActions.insideScroller).toBe(true);
			expect(scrolledActions.opaqueHover).toBe(true);
			expect(scrolledActions.scrollLeft).toBeGreaterThan(0);
		} finally {
			await browser.setWindowSize(originalSize.width, originalSize.height);
		}
	});

	it("opens adjacent Argo Application details by accessible name", async () => {
		await $('button[aria-label="Open workspace navigation"]').click();
		const navigation = await $('[data-slot="sheet-content"]');
		await navigation.$('[role="treeitem"]*=GitOps').click();
		await $('button[aria-label="Live updates and refresh options"]').click();
		const refresh = await $("button=Refresh (clear cache)");
		await refresh.waitForEnabled();
		await refresh.click();
		await $("button=Refresh (clear cache)").waitForEnabled();
		await expect($("body")).not.toHaveText(expect.stringContaining("Refresh failed:"));

		await browser.keys("Escape");
		const firstDetails = await revealGitOpsDetails("platform-argocd");
		await firstDetails.click();
		await expect($('button[aria-label="Pin Application platform-argocd"]')).toBeDisplayed();
		await $('button[aria-label="Close resource details"]').click();

		const keyboardDetails = await revealGitOpsDetails("platform-argocd");
		await keyboardDetails.scrollIntoView();
		await browser.execute((element: HTMLElement) => element.focus(), keyboardDetails);
		await browser.keys("Enter");
		await expect($('button[aria-label="Pin Application platform-argocd"]')).toBeDisplayed();
		await $('button[aria-label="Close resource details"]').click();

		const secondDetails = await revealGitOpsDetails("platform-cilium");
		await secondDetails.click();
		await expect($('button[aria-label="Pin Application platform-cilium"]')).toBeDisplayed();
		await $('button[aria-label="Close resource details"]').click();
	});

	it("identifies the typed browser-only source", async () => {
		await $('button[aria-label="Open settings"]').click();
		await $("button=Kubeconfig").click();
		await expect($("body")).toHaveText(expect.stringContaining("Browser mock"));
	});
});
