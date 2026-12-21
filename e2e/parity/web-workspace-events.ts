import type { WebActions } from "./web-action";

export const workspaceEventsActions = {
	async expectWorkspaceEvents(page, step) {
		const view = page.getByRole("region", { name: "Workspace events" });
		await view.getByRole("heading", { name: `${step.scope} · mock-dev`, exact: true }).waitFor();
		const denied = view.getByText("KubeCove does not have permission for this", { exact: true });
		const empty = view.getByText("No events match these filters.", { exact: true });
		await denied.waitFor({ state: step.state === "denied" ? "visible" : "hidden" });
		await empty.waitFor({ state: step.state === "filtered" ? "visible" : "hidden" });
		const rows = view.getByRole("listitem").filter({ has: page.locator("strong") });
		for (const fields of step.rows) {
			let row = rows;
			for (const field of fields) row = row.filter({ hasText: field });
			await row.waitFor();
		}
		if (await rows.count() !== step.rows.length) throw new Error(`Unexpected events: ${await rows.allTextContents()}`);
	},
} satisfies Partial<WebActions>;
