import type { PlanConfirmation, PlanPreview, PlanRequest, PlanRun, PlanRunRequest } from "./plans-types";
import { sanitizeKubeconfigRequest } from "./tauri-args";
import type { TauriClient } from "./tauri-runtime";

/** Reviews every object of the Plan and replaces the pending review. Nothing is written. */
export async function previewPlan(client: TauriClient, request: PlanRequest): Promise<PlanPreview> {
	return client.invoke<PlanPreview>("preview_plan", { request: sanitizeKubeconfigRequest(request) });
}

/** Starts the reviewed Plan once. Never call it again for the same review, also after an error. */
export async function startPlan(client: TauriClient, confirmation: PlanConfirmation): Promise<PlanRun> {
	return client.invoke<PlanRun>("start_plan", { confirmation });
}

export async function getPlanRun(client: TauriClient, request: PlanRunRequest): Promise<PlanRun> {
	return client.invoke<PlanRun>("get_plan_run", { request });
}

/** The runs of this session, newest first. Read them after a reconnect instead of starting again. */
export async function listPlanRuns(client: TauriClient): Promise<PlanRun[]> {
	return client.invoke<PlanRun[]>("list_plan_runs");
}

/** The item in flight still finishes. Later items are not started. */
export async function stopPlanRun(client: TauriClient, request: PlanRunRequest): Promise<PlanRun> {
	return client.invoke<PlanRun>("stop_plan_run", { request });
}
