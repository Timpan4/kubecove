import type { PlanFailurePolicy, PlanIntent, PlanPreview, PlanRun } from "../../src/lib/plans-types";
import { getPlanRun, previewPlan, startPlan } from "../../src/lib/tauri-plans";
import type { TauriClient } from "../../src/lib/tauri-runtime";
import { assertHonestRun, evictions, runEnded } from "./plan-proof";
import { CommandFailure, eventually, type Lab } from "./recovery-session";

/** The calls both clients make, in one context. */
export function planDriver(client: TauriClient, context: string) {
	const preview = (intent: PlanIntent, onFailure: PlanFailurePolicy = "stop") => previewPlan(client, { clusterContext: context, intent, onFailure });
	const start = (reviewed: PlanPreview, through = client) => {
		if (!reviewed.reviewId) throw new Error(`the Plan cannot be confirmed: ${reviewed.blockedReason ?? "no reason given"}; ${describeItems(reviewed)}`);
		return startPlan(through, { reviewId: reviewed.reviewId });
	};
	/** Reads the run until it ends. The first read that contradicts the review fails the spec. */
	const ended = async ({ runId }: Pick<PlanRun, "runId">, reviewed: PlanPreview, timeoutMs = 120_000) => {
		const run = await eventually("the Plan to end", async () => {
			const read = await getPlanRun(client, { runId });
			return runEnded(read) || !isHonestRun(read, reviewed) ? read : undefined;
		}, timeoutMs, 500);
		assertHonestRun(run, reviewed);
		return run;
	};
	return {
		preview, start, ended,
		run: async (reviewed: PlanPreview, timeoutMs?: number) => ended(await start(reviewed), reviewed, timeoutMs),
	};
}

function isHonestRun(run: PlanRun, reviewed: PlanPreview) {
	try { assertHonestRun(run, reviewed); return true; } catch { return false; }
}

const describeItems = ({ items }: PlanPreview) => items.filter(({ review }) => review !== "ready").map(({ target, review, reason }) => `${target.name} is ${review}: ${reason ?? ""}`).join("; ");

/** What the user reads when nothing can be confirmed. Fails when the Plan can be confirmed. */
export async function notConfirmable(preview: Promise<PlanPreview>): Promise<string> {
	try {
		const result = await preview;
		if (result.reviewId) throw new Error("the Plan can be confirmed");
		return `${result.blockedReason ?? ""}; ${describeItems(result)}`;
	} catch (error) {
		if (error instanceof CommandFailure) return error.message;
		throw error;
	}
}

export const evictionCount = async (lab: Lab) => evictions(await lab.kubectl(["get", "--raw", "/metrics"]));
