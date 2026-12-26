import type { PlanItemOutcome, PlanRun } from "../../src/lib/plans-types";
import { getPlanRun, startPlan } from "../../src/lib/tauri-plans";
import { eventually, type Lab } from "./recovery-session";

const finished = ({ state }: PlanRun) => state !== "running" && state !== "stopping";
export const outcomeOf = ({ target, state }: PlanItemOutcome) => `${state} ${target.kind} ${target.name}`;

/** Starts a reviewed Plan once and follows the run to its end. */
export async function runPlan(lab: Lab, reviewId: string | undefined, timeoutMs = 60_000) {
	if (!reviewId) throw new Error("only a confirmable review can run");
	const started = await startPlan(lab.client, { reviewId });
	return finished(started) ? started : eventually("the Plan run to end", async () => {
		const run = await getPlanRun(lab.client, { runId: started.runId });
		return finished(run) ? run : undefined;
	}, timeoutMs, 500);
}
