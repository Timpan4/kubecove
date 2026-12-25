import { execFile } from "node:child_process";
import { promisify } from "node:util";
import type { HelmOperationIntent, HelmOperationPreview, HelmOperationRun } from "../../src/lib/helm-operations-types";
import { approveHelmChartSource, fetchHelmChart, getHelmOperationRun, getHelmOperationState, listHelmChartVersions, loadHelmChartFile, previewHelmOperation, removeHelmChartSource, startHelmOperation } from "../../src/lib/tauri-helm-operations";
import type { TauriClient } from "../../src/lib/tauri-runtime";
import type { PackedChart } from "./chart-archive";
import { CommandFailure, eventually, type Lab } from "./recovery-session";

const run = promisify(execFile);
const finished = ({ state }: HelmOperationRun) => state !== "running" && state !== "stopping";

/** The pinned Helm of the lab, as the independent witness of what a release record says. */
export async function helm(args: string[]): Promise<string> {
	const binary = process.env.KUBECOVE_E2E_HELM;
	if (!binary) throw new Error("the runner did not name its Helm");
	return (await run(binary, args, { env: process.env, maxBuffer: 16 * 1024 * 1024 })).stdout;
}

export type HelmRevision = { revision: number; status: string; chart: string };
export const helmHistory = async (name: string, namespace: string): Promise<HelmRevision[]> => JSON.parse(await helm(["history", name, "-n", namespace, "-o", "json"]));

/** Every call of the `helm_operations` area that the lab specs make. `answers` holds all that a client received. */
export function helmCalls(lab: Lab) {
	const answers: string[] = [];
	const client: TauriClient = {
		async invoke<T, Args extends object = object>(command: string, args?: Args): Promise<T> {
			try {
				const answer = await lab.client.invoke<T, Args>(command, args);
				answers.push(JSON.stringify(answer) ?? "");
				return answer;
			} catch (error) {
				answers.push(String(error));
				throw error;
			}
		},
	};

	async function approve(name: string, url: string) {
		const source = await approveHelmChartSource(client, { name, url });
		lab.cleanup(async () => { await removeHelmChartSource(client, { sourceId: source.id }); });
		return {
			versions: async (chart: string) => (await listHelmChartVersions(client, { sourceId: source.id, chart })).map(({ version }) => version),
			fetch: (chart: string, version: string) => fetchHelmChart(client, { sourceId: source.id, chart, version }),
		};
	}

	function release(name: string, namespace: string, clusterContext = lab.admin) {
		const target = { clusterContext, namespace, name };
		const preview = (intent: HelmOperationIntent) => previewHelmOperation(client, { target, intent });
		const start = ({ reviewId, blockedReason }: HelmOperationPreview) => {
			if (!reviewId) throw new Error(`only a confirmable review can run: ${blockedReason ?? "no reason given"}`);
			return startHelmOperation(client, { reviewId });
		};
		return {
			state: () => getHelmOperationState(client, { target }),
			preview, start,
			/** Starts the review once and follows the run to its end. */
			async run(review: HelmOperationPreview) {
				const { runId } = await start(review);
				return eventually("the Helm operation to end", async () => {
					const current = await getHelmOperationRun(client, { runId });
					return finished(current) ? current : undefined;
				}, 180_000);
			},
			/** Why an operation cannot be confirmed, from the review or from the refused call. */
			async refused(intent: HelmOperationIntent): Promise<string> {
				let review: HelmOperationPreview;
				try { review = await preview(intent); } catch (error) {
					if (error instanceof CommandFailure) return error.message;
					throw error;
				}
				if (review.reviewId) throw new Error("the operation can be confirmed");
				return review.blockedReason ?? "";
			},
		};
	}

	return {
		answers, approve, release,
		load: ({ name, version, archive }: PackedChart) => loadHelmChartFile(client, { fileName: `${name}-${version}.tgz`, content: archive.toString("base64") }),
	};
}
