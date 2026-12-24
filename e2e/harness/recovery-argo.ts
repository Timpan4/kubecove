import { setTimeout as sleep } from "node:timers/promises";
import type { ArgoManagedResource, ArgoOperationAction, ArgoOperationPreflight, ArgoOperationRequest } from "../../src/lib/gitops-types";
import type { RecoveryAction, RecoveryRequest } from "../../src/lib/recovery-types";
import { connectArgoServer, disconnectArgoServer, discoverArgoServers, preflightArgoOperation, runArgoOperation } from "../../src/lib/tauri-argo";
import { getRecoverySnapshot } from "../../src/lib/tauri-recovery";
import type { TauriClient } from "../../src/lib/tauri-runtime";
import type { JsonObject, JsonValue } from "../../src/lib/types";
import type { LabObject } from "./lab-owner";
import { type ArgoLabNames, argoObjects, configFiles, type DeliveryMode, deliveryFiles, namespaceObject } from "./recovery-fixtures";
import { finishedArgoOperations, submitReviewed } from "./recovery-proof";
import { deploymentRef, eventually, type Lab, recoveryTarget } from "./recovery-session";

const applicationKind = "application.v1alpha1.argoproj.io";

export type ArgoSync = { revision?: string; revisions?: string[]; source?: JsonValue; syncOptions?: string[]; resources?: JsonValue[] };
export type ArgoApplication = LabObject & {
	metadata: { uid: string; resourceVersion: string };
	spec: { project: string };
	operation?: JsonValue;
	status?: {
		sync?: { status?: string; revision?: string };
		health?: { status?: string };
		history?: { id: number; revision?: string }[];
		operationState?: { phase: string; startedAt: string; message?: string; operation: { sync?: ArgoSync }; syncResult?: { revision?: string; revisions?: string[] } };
	};
};

type Transport = { context?: string; connectionId?: string };
type Change = Partial<Pick<ArgoOperationRequest, "revision" | "prune" | "dryRun" | "historyId" | "resourceAction">> & { resources?: ArgoManagedResource[] };

/** No client follows a refresh. */
type FollowedAction = Exclude<ArgoOperationAction, "refresh" | "hardRefresh">;

const recoveryActions = {
	sync: "argoSync", retry: "argoRetry", rollback: "argoRollback", terminate: "argoTerminate", resourceAction: "argoResourceAction",
} satisfies Record<FollowedAction, RecoveryAction>;

/** The private Service tunnel to the lab's own Argo CD. Its admin password stays in this process and is not remembered. */
export async function connectLabArgo(lab: Lab, id: string) {
	const server = (await discoverArgoServers(lab.client, lab.admin)).find(({ endpoint }) => endpoint?.kind === "serviceTunnel" && endpoint.namespace === "argocd" && endpoint.serviceName === "argocd-server");
	if (server?.endpoint?.kind !== "serviceTunnel" || !server.targetPod) throw new Error("the lab's Argo CD Service tunnel was not discovered");
	const password = Buffer.from(await lab.kubectl(["get", "secret", "argocd-initial-admin-secret", "-n", "argocd", "-o", "jsonpath={.data.password}"]), "base64").toString("utf8");
	const { namespace, serviceName } = server.endpoint;
	const { connected } = await connectArgoServer(lab.client, {
		id, serverUrl: "", endpoint: { ...server.endpoint, scheme: "http" }, username: "admin", password,
		insecureTls: false, rememberCredential: false, clusterContext: lab.admin, workspaceId: id,
		confirmedTarget: { namespace, serviceName, podName: server.targetPod },
	});
	if (!connected) throw new Error("the lab's Argo CD refused the connection");
	lab.cleanup(() => disconnectArgoServer(lab.client, id));
	return id;
}

/** One Application, its project and its destination namespace, with one good commit already delivered. */
export async function argoDelivery(lab: Lab, names: Omit<ArgoLabNames, "branch" | "path"> & { mode?: DeliveryMode }) {
	const { name, namespace, applicationNamespace = "argocd", mode = "ready", morePaths = [] } = names;
	const branch = `lab-${namespace}`;
	const path = "app";
	const workload = deploymentRef(lab.admin, name, namespace);

	const commit = (next: DeliveryMode, marker: string) => lab.commit({ branch, message: `${next} ${marker}`, files: deliveryFiles(path, { name, namespace, owner: lab.owner, mode: next, marker }) });
	const read = () => lab.get<ArgoApplication>(applicationKind, name, applicationNamespace);
	const patch = (change: JsonObject) => lab.merge(applicationKind, name, applicationNamespace, change);
	/** The controller's own count of the operations it finished for this Application. */
	const finished = async () => {
		const { metadata: { uid } } = await read();
		return finishedArgoOperations(await lab.list("events", applicationNamespace, `--field-selector=involvedObject.uid=${uid}`), uid);
	};
	/** Waits for the operation after `previous` to end, as Argo CD records it. */
	const ended = async (previous: string | undefined, timeoutMs = 120_000) => {
		const done = await eventually(`the next operation of ${name} to end`, async () => {
			const operation = (await read()).status?.operationState;
			return operation && operation.startedAt !== previous && !["Running", "Terminating"].includes(operation.phase) ? operation : undefined;
		}, timeoutMs);
		// Argo CD records start times in whole seconds, and they tell two operations apart.
		await sleep(1_100);
		return done;
	};
	const running = (previous?: string) => eventually(`${name} to run its operation`, async () => {
		const operation = (await read()).status?.operationState;
		return operation?.phase === "Running" && operation.startedAt !== previous ? operation : undefined;
	});
	/** Starts a sync outside KubeCove, like another operator would. */
	const syncElsewhere = () => patch({ operation: { initiatedBy: { username: "lab" }, sync: {} } });

	async function review(action: ArgoOperationAction, { context = lab.admin, connectionId }: Transport = {}, change: Change = {}, client: TauriClient = lab.client) {
		const live = await read();
		const { uid, resourceVersion } = live.metadata;
		const preflight = await preflightArgoOperation(client, {
			transport: connectionId ? "connected" : "kubernetes", connectionId, clusterContext: context, action, resourceVersion, resources: [],
			application: { name, namespace: applicationNamespace, project: live.spec.project, uid, resourceVersion, workspaceId: connectionId },
			...change,
		});
		if (!preflight.sessionId) throw new Error(`KubeCove did not review ${action}: ${preflight.reason ?? "no reason"}`);
		return { ...preflight, sessionId: preflight.sessionId };
	}
	const run = ({ sessionId }: Pick<ArgoOperationPreflight, "sessionId">, client: TauriClient = lab.client) => {
		if (!sessionId) throw new Error("only a reviewed operation can run");
		return runArgoOperation(client, { sessionId, confirmation: sessionId });
	};

	/** Everything a report needs, read before the write as the recovery contract asks. */
	async function baseline(action: FollowedAction, intendedRevisions: string[], context = lab.admin): Promise<RecoveryRequest> {
		const target = recoveryTarget(await read());
		const snapshot = await getRecoverySnapshot(lab.client, context, target, workload);
		return { target, action: recoveryActions[action], snapshot, submittedAt: new Date().toISOString(), intendedRevisions, workload };
	}
	/** Reviews, reads the baseline and submits. Returns the request to observe the result with. */
	async function operate(action: FollowedAction, intendedRevisions: string[], transport?: Transport, change?: Change) {
		const { reviewed: { request, preflight }, result } = await submitReviewed(
			async () => {
				const preflight = await review(action, transport, change);
				return { preflight, request: await baseline(action, intendedRevisions, transport?.context) };
			},
			(reviewed) => run(reviewed.preflight),
		);
		return { request, preflight, result };
	}

	/** Reviews and submits where the result is read from Argo CD itself, not from a recovery report. */
	const submit = (action: ArgoOperationAction, transport?: Transport, change?: Change) => submitReviewed(() => review(action, transport, change), (reviewed) => run(reviewed));

	await lab.create([namespaceObject(namespace)]);
	// The other paths come first, so every later commit has them.
	for (const extra of morePaths) await lab.commit({ branch, message: `add ${extra}`, files: configFiles(extra, { name: `${name}-${extra}`, namespace, owner: lab.owner }) });
	const first = await commit(mode, "first");
	const objects = argoObjects({ ...names, branch, path });
	await lab.create(objects);
	await syncElsewhere();
	const delivered = await ended(undefined);
	if (delivered.phase !== "Succeeded") throw new Error(`the first delivery of ${name} failed: ${delivered.message ?? delivered.phase}`);
	await eventually(`the first Pods of ${name}`, async () => (await lab.workload(name, namespace)).ready([]) || undefined);

	return { name, namespace, applicationNamespace, branch, workload, first, commit, read, patch, finished, ended, running, syncElsewhere, review, run, baseline, operate, submit, objects };
}
export type ArgoDelivery = Awaited<ReturnType<typeof argoDelivery>>;
