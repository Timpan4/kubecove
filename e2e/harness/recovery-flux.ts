import type { RecoveryRequest } from "../../src/lib/recovery-types";
import { getRecoverySnapshot } from "../../src/lib/tauri-recovery";
import type { TauriClient } from "../../src/lib/tauri-runtime";
import type { JsonObject } from "../../src/lib/types";
import { fluxNamespace } from "./flux";
import type { LabObject } from "./lab-owner";
import { chartFiles, type DeliveryMode, deliveryFiles, fluxObjects, helmReleaseObject, namespaceObject } from "./recovery-fixtures";
import { submitReviewed } from "./recovery-proof";
import { deploymentRef, eventually, type Lab, recoveryTarget, resourceArgument } from "./recovery-session";

/** The commands of ADR 0039, as their contract describes them. */
type FluxOperation = "reconcile" | "suspend" | "resume";
type FluxPreview = {
	reviewId: string;
	warnings: string[];
	queuedChange?: { state: string };
	observation: Pick<RecoveryRequest, "target" | "action" | "requestToken" | "intendedRevisions">;
};
type FluxResult = { submission: "accepted" | "unconfirmed"; submittedAt: string; observation: FluxPreview["observation"] };

export const requestedAt = "reconcile.fluxcd.io/requestedAt";

type FluxObject = LabObject & {
	metadata: { uid: string; generation: number };
	spec: { suspend?: boolean };
	status?: {
		artifact?: { revision: string };
		conditions?: { type: string; status: string; observedGeneration?: number; message?: string }[];
		lastAttemptedRevision?: string;
		lastAppliedRevision?: string;
		lastHandledReconcileAt?: string;
		history?: { totalReconciliations?: number; version?: number }[];
	};
};

export const isFluxReady = (object: FluxObject) => object.status?.conditions?.find(({ type }) => type === "Ready")?.status;

/** One branch, its GitRepository, and a Kustomization or HelmRelease that already delivered a good commit. */
export async function fluxDelivery(lab: Lab, { name, namespace, helm = false }: { name: string; namespace: string; helm?: boolean }) {
	const branch = `lab-${namespace}`;
	const path = helm ? "chart" : "app";
	const workload = deploymentRef(lab.admin, name, namespace);
	const [source, kustomization] = fluxObjects({ name, namespace, branch, path });
	if (!source || !kustomization) throw new Error("the Flux fixture is incomplete");
	const applier = helm ? helmReleaseObject({ name, namespace, branch, path, release: name }) : kustomization;

	const commit = (mode: DeliveryMode, marker: string) => {
		const delivery = { name, namespace, owner: lab.owner, mode, marker };
		return lab.commit({ branch, message: `${mode} ${marker}`, files: helm ? chartFiles(path, delivery) : deliveryFiles(path, delivery) });
	};
	const read = (object: LabObject = applier) => lab.get<FluxObject>(resourceArgument(object), object.metadata.name, fluxNamespace);
	const patch = (change: JsonObject, object: LabObject = applier) => lab.merge(resourceArgument(object), object.metadata.name, fluxNamespace, change);
	const revisionOf = (commitId: string) => `${branch}@sha1:${commitId}`;
	/** Has Flux fetch a commit outside KubeCove. A new artifact also starts whatever uses the source. */
	async function fetchElsewhere(commitId: string) {
		await patch({ metadata: { annotations: { [requestedAt]: new Date().toISOString() } } }, source);
		await eventually(`Flux to fetch ${commitId}`, async () => (await read(source)).status?.artifact?.revision === revisionOf(commitId) || undefined);
	}

	async function review(operation: FluxOperation, context = lab.admin, object: LabObject = applier) {
		const target = recoveryTarget(await read(object));
		return lab.client.invoke<FluxPreview>("preview_flux_operation", { request: { target: { clusterContext: context, ...target }, operation } });
	}
	const execute = ({ reviewId }: Pick<FluxPreview, "reviewId">, client: TauriClient = lab.client) => client.invoke<FluxResult>("execute_flux_operation", { confirmation: { reviewId } });
	const reviewed = async (operation: FluxOperation, object: LabObject = applier) => {
		const preview = await review(operation, lab.admin, object);
		return { preview, snapshot: await getRecoverySnapshot(lab.client, lab.admin, preview.observation.target, object === source ? undefined : workload) };
	};
	const requestFor = ({ preview, snapshot }: Awaited<ReturnType<typeof reviewed>>, submittedAt: string, object: LabObject = applier): RecoveryRequest => ({
		...preview.observation, snapshot, submittedAt, workload: object === source ? undefined : workload,
	});
	/** Reviews, reads the baseline and submits once. Returns the request to observe the result with. */
	async function operate(operation: FluxOperation, object: LabObject = applier) {
		const done = await submitReviewed(() => reviewed(operation, object), ({ preview }) => execute(preview));
		return { preview: done.reviewed.preview, result: done.result, request: requestFor(done.reviewed, done.result.submittedAt, object) };
	}

	await lab.create([namespaceObject(namespace)]);
	const first = await commit("ready", "first");
	await lab.create([source, applier]);
	await eventually(`the first delivery of ${name}`, async () => isFluxReady(await read()) === "True" && (await lab.workload(name, namespace)).ready([]) || undefined, 180_000);

	return { name, namespace, source, applier, workload, first, commit, read, patch, revisionOf, fetchElsewhere, review, execute, reviewed, requestFor, operate };
}
export type FluxDelivery = Awaited<ReturnType<typeof fluxDelivery>>;
