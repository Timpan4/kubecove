import { applicationSpecFromYaml } from "../../../src/features/gitops/argo-application-yaml";
import type { RecoveryAction, RecoveryReport, RecoveryRequest, RecoverySnapshot } from "../../../src/lib/recovery-types";
import type { TauriClient } from "../../../src/lib/tauri";
import { type ArgoRecoveryState, argoRecoverySubmissions, configureArgoRecovery } from "../../../src/lib/tauri-dev-mock-argo-recovery";
import type { ArgoApplicationInspector, ArgoApplicationRef, ArgoManagedResource, ArgoOperationPreflight, ArgoOperationRequest, ArgoResourceComparison, ResourceDetailsFull, ResourceSummary } from "../../../src/lib/types";
import { automatedPrune } from "./export-argo";

const CONTEXT = "mock-dev";
const REVISION = "9b7e4d2c81f05a3e6d9c2b1a0f8e7d6c5b4a3921";

type ReviewedAction = "retry" | "terminate" | "resourceAction" | "sync" | "refresh";
type Event = ArgoRecoveryState | `review:${ReviewedAction}` | "run";

/** Every order of setups, reviews and submissions that `argo-recovery.json` plays. */
const PLAYS: Event[][] = [
	["blocked", "review:retry", "run", "recovered"],
	["blocked", "review:retry", "run", "still-failing"],
	["blocked", "review:retry", "lost-answer", "run"],
	["blocked", "review:retry", "lost-answer-stored", "run", "recovered"],
	["blocked", "review-fails", "review:retry"],
	["blocked", "review:resourceAction", "run"],
	["blocked", "review:resourceAction", "withdrawn", "run"],
	["running", "review:terminate", "run"],
	["running", "review:terminate", "replaced", "run"],
	["running", "review:terminate", "lost-answer", "run"],
	["blocked", "review:refresh", "lost-answer", "run", "review:refresh"],
	["several-sources", "review:sync"],
	["blocked", "review:sync", "run", "still-failing", "recovered"],
	["blocked", "review:resourceAction", "lost-answer-stored", "run", "recovered"],
	["several-workloads", "review:retry", "run", "recovered"],
];

const RECOVERY_ACTIONS = { sync: "argoSync", retry: "argoRetry", terminate: "argoTerminate", resourceAction: "argoResourceAction" } as const satisfies Record<Exclude<ReviewedAction, "refresh">, RecoveryAction>;

interface Answer<Value> {
	value?: Value;
	error?: { kind: string; message: string };
}

/** What the clients read after one more event of a play. */
interface RecoveryNode {
	operationState: ArgoApplicationInspector["operationState"];
	actions: ArgoResourceComparison["availableActions"];
	yaml: string;
	submissions: number;
	workload: RecoveryRequest["workload"];
	snapshot: RecoverySnapshot;
	review: { request: ArgoOperationRequest; answer: Answer<ArgoOperationPreflight> } | undefined;
	run: Answer<object> | undefined;
	followed: RecoveryRequest | null;
	report: RecoveryReport | null;
}

async function answer<Value>(call: () => Promise<Value>): Promise<Answer<Value>> {
	try {
		return { value: await call() };
	} catch (error) {
		// SAFETY: the recovery mock refuses with the shape of a Rust AppError.
		const { kind, message } = error as { kind?: string; message: string };
		if (!kind) throw error;
		return { error: { kind, message } };
	}
}

/** What the mock answers about the Applications whose operations the shared Argo CD fixture scripts. */
async function exportObserved(client: TauriClient, operations: { request: ArgoOperationRequest }[]) {
	const observed = new Map<string, { snapshot: RecoverySnapshot; report: object }>();
	for (const { request: { action, application, clusterContext } } of operations) {
		const { apiVersion, namespace, name, uid } = application;
		const key = `${clusterContext}/${namespace}/${name}`;
		if (!["sync", "rollback"].includes(action) || observed.has(key) || !clusterContext || !apiVersion || !namespace || !uid) continue;
		const target = { apiVersion, kind: "Application", namespace, name, uid };
		const snapshot = await client.invoke<RecoverySnapshot>("get_recovery_snapshot", { clusterContext, target });
		const request: RecoveryRequest = { target, action: "argoSync", snapshot, submittedAt: "", intendedRevisions: [] };
		observed.set(key, { snapshot, report: await client.invoke<object>("get_recovery_report", { clusterContext, request }) });
	}
	return [...observed.values()];
}

/** What the mock answers after each event, so that the GPUI fixture replays it without its logic. */
export async function exportArgoRecovery(client: TauriClient, applications: { details: ResourceDetailsFull }[], operations: { request: ArgoOperationRequest }[], kubeconfigEnvVar: string | null) {
	const details = applications.map((entry) => entry.details).find(({ summary }) => summary.name === "tenant-ledger");
	if (!details) throw new Error("Missing Application tenant-ledger");
	const reference: ArgoApplicationRef = { name: details.summary.name, namespace: details.summary.namespace ?? null, project: null, resourceVersion: null, uid: null, apiVersion: details.summary.apiVersion ?? null, context: CONTEXT, workspaceId: null };
	const inspect = (transport: string) => client.invoke<ArgoApplicationInspector>("get_argo_application_inspector", { clusterContext: CONTEXT, application: reference, transport, connectionId: transport === "connected" ? "export" : null });
	const { application, resources } = await inspect("connected");
	const { uid, namespace, apiVersion } = application;
	const ledger = resources.find((resource) => resource.kind === "StatefulSet");
	if (!uid || !namespace || !apiVersion || !ledger) throw new Error("Application tenant-ledger has no identity or StatefulSet");
	const target = { apiVersion, kind: "Application", namespace, name: application.name, uid };
	const resource: ArgoManagedResource = { group: ledger.group, version: ledger.version, kind: ledger.kind, namespace: ledger.namespace, name: ledger.name };
	const workload = { cluster: CONTEXT, apiVersion: `${ledger.group}/${ledger.version}`, kind: "StatefulSet", namespace: ledger.namespace ?? undefined, name: ledger.name ?? "" };
	// The same StatefulSet as the row the user opens, for a play that starts there.
	const rows = await client.invoke<ResourceSummary[]>("list_resources", { clusterContext: CONTEXT });
	const row = rows.find((candidate) => candidate.kind === "StatefulSet" && candidate.namespace === ledger.namespace && candidate.name === ledger.name);
	if (!row) throw new Error("Missing the StatefulSet row of tenant-ledger");
	const opened = await client.invoke<ResourceDetailsFull & { metadata?: { uid?: string } }>("get_resource_details", { clusterContext: CONTEXT, kind: row.kind, name: row.name, namespace: row.namespace });
	const openedUid = row.uid ?? opened.summary.uid ?? opened.metadata?.uid;
	const origin = { ...workload, ...(openedUid && { uid: openedUid }) };

	function request(action: ReviewedAction, kubernetes: boolean, yaml: string): ArgoOperationRequest {
		const sync = action === "sync";
		return {
			connectionId: null, transport: kubernetes ? "kubernetes" : "connected", application, action, revision: null, resources: action === "resourceAction" ? [resource] : [],
			prune: sync ? automatedPrune(applicationSpecFromYaml(yaml)?.syncPolicy) : null, dryRun: sync ? false : null, replace: sync ? false : null, historyId: null,
			resourceAction: action === "resourceAction" ? "scale" : null, resourceActionParameters: action === "resourceAction" ? { replicas: "3" } : null,
			resourceVersion: application.resourceVersion ?? null, clusterContext: CONTEXT, kubeconfigEnvVar, syncPayload: null,
		};
	}

	const observed = await exportObserved(client, operations);
	const nodes: Record<string, RecoveryNode> = {};
	try {
		for (const play of PLAYS) {
			configureArgoRecovery("base");
			let path = "";
			let reviewed: ReviewedAction | null = null;
			let followed: RecoveryRequest | null = null;
			let recovers: typeof origin | typeof workload | undefined;
			let { yaml } = details;
			// Those plays open the Application without connecting to Argo CD.
			const fromWorkload = play[0] === "several-workloads";
			const kubernetes = fromWorkload || play.includes("review:sync");
			for (const event of play) {
				path = path ? `${path}/${event}` : event;
				const snapshot = () => client.invoke<RecoverySnapshot>("get_recovery_snapshot", { clusterContext: CONTEXT, target, workload: recovers });
				let review: { request: ArgoOperationRequest; answer: Answer<ArgoOperationPreflight> } | undefined;
				let run: Answer<object> | undefined;
				if (event === "run") {
					if (!reviewed) throw new Error(`${path} submits nothing`);
					const before = await snapshot();
					run = await answer(() => client.invoke<object>("run_argo_operation", { confirmation: { sessionId: "mock-recovery-session", confirmation: "mock-recovery-session" } }));
					// A refresh changes nothing to recover.
					followed = reviewed === "refresh" ? null : {
						target, action: RECOVERY_ACTIONS[reviewed], snapshot: before, submittedAt: "",
						...(run.error?.kind === "transport" && { submissionUnconfirmed: true }),
						intendedRevisions: reviewed === "retry" ? [REVISION] : [],
						...(recovers && { workload: recovers }),
					};
				} else if (event.startsWith("review:")) {
					// SAFETY: the prefix leaves exactly the reviewed action of `Event`.
					reviewed = event.slice("review:".length) as ReviewedAction;
					if (reviewed === "resourceAction") recovers = workload;
					else recovers = fromWorkload ? origin : undefined;
					const asked = request(reviewed, kubernetes, yaml);
					review = { request: asked, answer: await answer(() => client.invoke<ArgoOperationPreflight>("preflight_argo_operation", { request: asked })) };
				} else {
					// SAFETY: every other event is a mock state.
					configureArgoRecovery(event as ArgoRecoveryState);
				}
				const comparison = await client.invoke<ArgoResourceComparison>("get_argo_resource_comparison", { clusterContext: CONTEXT, application, connectionId: "export", transport: "connected", resource });
				// The read that opens the Application in both clients.
				({ yaml } = await client.invoke<{ yaml: string }>("get_dynamic_resource_details", { clusterContext: CONTEXT, resourceKind: { kind: "Application" }, name: application.name, namespace }));
				if (!applicationSpecFromYaml(yaml)) throw new Error(`${path} has no Application spec`);
				nodes[path] = {
					operationState: (await inspect("connected")).operationState,
					actions: comparison.availableActions,
					yaml,
					submissions: argoRecoverySubmissions(),
					workload: recovers,
					snapshot: await snapshot(),
					review,
					run,
					followed,
					report: followed && await client.invoke<RecoveryReport>("get_recovery_report", { clusterContext: CONTEXT, request: followed }),
				};
			}
		}
	} finally {
		configureArgoRecovery("base");
	}
	return { application: application.name, resource: ledger.kind, observed, nodes };
}
