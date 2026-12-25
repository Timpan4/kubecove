import type { PlanItem, PlanPreview, PlanRun } from "../../src/lib/plans-types";

/** Sums one API server counter over the series that carry every wanted label. */
export function counter(metrics: string, name: string, labels: Record<string, string>) {
	let total = 0;
	for (const line of metrics.split("\n")) {
		if (!line.startsWith(`${name}{`)) continue;
		const end = line.lastIndexOf("}");
		const found = new Map([...line.slice(name.length + 1, end).matchAll(/(\w+)="((?:[^"\\]|\\.)*)"/g)].map(([, key, value]) => [key, value]));
		if (Object.entries(labels).every(([key, value]) => found.get(key) === value)) total += Number(line.slice(end + 1).trim().split(" ")[0]);
	}
	return total;
}

/** Evictions that the API server really carried out. Dry runs and refusals have other labels. */
export const evictions = (metrics: string) => counter(metrics, "apiserver_request_total", { resource: "pods", subresource: "eviction", code: "201", dry_run: "" });

export const runEnded = ({ state }: Pick<PlanRun, "state">) => state !== "running" && state !== "stopping";

/** Fails on a run that lost an item, or that claims more than its items show. */
export function assertHonestRun(run: PlanRun, preview: Pick<PlanPreview, "items" | "inputDigest">) {
	const expected = preview.items.map(({ id }) => id);
	if (JSON.stringify(run.items.map(({ id }) => id)) !== JSON.stringify(expected)) throw new Error("the run does not list the reviewed items in order");
	if (run.inputDigest !== preview.inputDigest) throw new Error("the run belongs to another input");
	const open = run.items.filter(({ state }) => state === "pending" || state === "running");
	if (runEnded(run) && open.length) throw new Error(`the run ended as ${run.state} with ${open.length} open items`);
	if (run.state === "completed") {
		const missed = run.items.filter(({ state }) => !["applied", "unchanged", "excluded"].includes(state));
		if (missed.length) throw new Error(`the run claims completion, but ${missed.map(({ target, state }) => `${target.name} is ${state}`).join(", ")}`);
	}
}

export function itemFor(preview: Pick<PlanPreview, "items">, name: string, operation?: PlanItem["operation"]) {
	const found = preview.items.filter((item) => item.target.name === name && (!operation || item.operation === operation));
	if (found.length !== 1) throw new Error(`the Plan has ${found.length} items for ${name}`);
	return found[0];
}

export function outcomeFor(run: PlanRun, item: Pick<PlanItem, "id">) {
	const found = run.items.find(({ id }) => id === item.id);
	if (!found) throw new Error(`the run has no outcome for ${item.id}`);
	return found;
}
