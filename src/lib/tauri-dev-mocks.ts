import type { StreamChannel } from "./stream-channel";
import { stringify } from "yaml";
import { cancelSignInRemoteMock, connectRemoteMock, disconnectRemoteMock, remoteMockStatus, saveWorkspaceMock, selectedDialogPath, selectedWorkspaceFile, signInLinkRemoteMock, signInRemoteMock, signOutEverywhereRemoteMock, signOutRemoteMock, startNewSessionRemoteMock } from "./settings-integration-mocks";
import { accountMockHandlers } from "./tauri-dev-mock-account";
import { argoApplicationSummary, argoApplicationYaml, argoMockHandlers, customResourceKinds, inventoryApplication, presentCustomResourceKinds } from "./tauri-dev-mock-argo";
import { areaHandlers } from "./tauri-dev-mock-areas";
import { argoRecoveryApplicationYaml, argoRecoveryHandlers } from "./tauri-dev-mock-argo-recovery";
import { budgetDocument } from "./tauri-dev-mock-budgets";
import { type MockArgs, type MockHandler, type MockLogOptions, type MockResult, readMockArgs } from "./tauri-dev-mock-contract";
import { beforeCoverageRead, coverageDelivery, coverageDetails, coverageHelm, coverageIncidents, coverageLogs, coverageRbac, coverageRollout, coverageSessions, coverageStopExec, coverageStopForward, coverageTopology, coverageYamlPreview, registerCoverageLogStream, stopCoverageLogStream, logPodsScripted } from "./tauri-dev-mock-coverage";
import { selectLogPods, startLogPods, stopLogPods } from "./tauri-dev-mock-log-pods";
import {
	deploymentRevisions,
	emptyTemplateRevisions,
	dockerResources,
	mockContexts,
	namespaces,
	now,
	operationsRevisions,
	resources,
	solidOnlyResources,
	source,
} from "./tauri-dev-mock-data";
import { gitOpsControllerHealthMock, gitOpsControllerRow } from "./tauri-dev-mock-gitops-controllers";
import { mockCase, mockCaseRows, workloadDiagnosis } from "./tauri-dev-mock-composition";
import { fluxAutomationRow } from "./tauri-dev-mock-flux-automation";
import { fluxOperationHandlers, fluxRecoveryHandlers, withFluxOperationIdentity } from "./tauri-dev-mock-flux-operations";
import { helmReleases } from "./tauri-dev-mock-gitops-data";
import { operationReleasesFor } from "./tauri-dev-mock-helm-operations";
import { deleteItems } from "./tauri-dev-mock-helm-operations-data";
import { paymentsConfig, paymentsPodSpec, withDetailStatusFixture } from "./tauri-dev-mock-detail-status";
import { evictedWorkerName, evictedWorkerStatus } from "./tauri-dev-mock-incidents";
import { addKubeconfigPathsMock, kubeContextsMock, kubeconfigSourceKeyMock, reorderKubeconfigPathsMock } from "./tauri-dev-mock-kubeconfig";
import { lintMockYaml } from "./tauri-dev-mock-lint";
import { liveEvents, liveResources, mockListVersion, registerMockWatch, stopMockWatch } from "./tauri-dev-mock-live";
import { operationMockHandlers } from "./tauri-dev-mock-operations";
import { pageReadResult } from "./tauri-dev-mock-pages";
import { endpointSliceDocument, endpointSliceRow, requestPathMock } from "./tauri-dev-mock-request-path";
import { rbacInspectionMock, rbacReviewMock } from "./tauri-dev-mock-rbac";
import { cleanupMockSessions, listMockExecs, listMockForwards, mockExecInput, resizeMockExec, startMockExec, startMockForward, stopMockExec, stopMockForward } from "./tauri-dev-mock-session-controls";
import { declaredColumnRows } from "./tauri-dev-mock-declared";
import { forbiddenListMessage, shellKubeconfigSourcesRead, shellRead, shellScopeRequests, shellTopology, shellWithoutRemoved } from "./tauri-dev-mock-shell";
import { deliveryObject, deliveryTraceMock } from "./tauri-dev-mock-delivery";
import { kedaHpaDocument, profileObjects, resourceProfileMock } from "./tauri-dev-mock-profile";
import { sourceConsumerObject, sourceConsumersMock } from "./tauri-dev-mock-source-consumers";
import { deliveryListHandlers, deliveryListObject } from "./tauri-dev-mock-delivery-list";
import { mockCompareSide, withMockIdentity } from "./tauri-dev-mock-compare";
import { mockStorageDiagnosis } from "./tauri-dev-mock-storage";
import { mockTiming } from "./tauri-dev-mock-timing";
import { networkTopology, ownershipTopology } from "./tauri-dev-mock-topology";
import { gatewayInspectionFor, gatewayRows } from "./tauri-dev-mock-gateway";
import { workspaceEventsFor } from "./tauri-dev-mock-workspace-events";
import { createMockChannel, type TauriClient } from "./tauri-runtime";
import type {
	AppUsageMetrics,
	BackendDiagnosticEvent,
	HelmReconciliationResource,
	HelmReleaseDetails,
	HelmReleaseList,
	HelmReleaseReconciliation,
	HelmReleaseSummary,
	IncidentCockpitSummary,
	IncidentSeverity,
    KubeconfigSourcesSummary,
	LiveSessionCleanupRequest,
	PodExecSessionMessage,
	PodExecSessionRequest,
	PodExecTerminalSize,
	PortForwardRequest,
	ResourceDetailsFull,
	ResourceEventSummary,
	ResourceListRequest,
	ResourceMetricsSummary,
	ResourceSummary,
	ResourceTopology,
	StatefulSetRevisions,
	StreamMessage,
	YamlApplyPreview,
} from "./types";
import { formatYamlDocument } from "./yamlFormat";


let failedWorkspaceContext: string | undefined;
export function failWorkspaceContext(context: string) { failedWorkspaceContext = context; }
// A held context answers its scope reads only when released, as a slow API server does.
let heldWorkspaceContext: { context: string; release: () => void; released: Promise<void> } | undefined;
export function holdWorkspaceContext(context: string) {
	if (heldWorkspaceContext) throw new Error(`Context "${heldWorkspaceContext.context}" is already held`);
	const { promise, resolve } = Promise.withResolvers<void>();
	heldWorkspaceContext = { context, release: resolve, released: promise };
}
export function releaseWorkspaceContext(context: string) {
	if (heldWorkspaceContext?.context !== context) throw new Error(`Context "${context}" is not held`);
	heldWorkspaceContext.release();
	heldWorkspaceContext = undefined;
}
interface LiveSessionArgs {
	request: PortForwardRequest & PodExecSessionRequest & LiveSessionCleanupRequest;
	sessionId: string;
	data: string;
	size: PodExecTerminalSize;
	channel: Pick<StreamChannel<PodExecSessionMessage>, "onmessage">;
}

const liveSessionHandlers = new Map<string, (live: LiveSessionArgs) => MockResult | Promise<MockResult>>([
	["start_pod_port_forward", (live) => startMockForward(live.request)],
	["start_pod_exec_session", (live) => startMockExec(live.request, live.channel)],
	["write_pod_exec_stdin", (live) => mockExecInput(live.sessionId, live.data)],
	["resize_pod_exec_terminal", (live) => resizeMockExec(live.sessionId, live.size)],
	["stop_pod_exec_session", async (live) => { await coverageStopExec(); return stopMockExec(live.sessionId); }],
	["stop_port_forward", async (live) => {
		await mockTiming.read("stop_port_forward", {}, () => true);
		coverageStopForward(live.sessionId, listMockForwards());
		return stopMockForward(live.sessionId);
	}],
	["stop_live_sessions_outside_scope", (live) => cleanupMockSessions(live.request)],
]);

declare global { var __kubecoveParityNoLatency: boolean | undefined; }

/**
 * `latencyMs` simulates each command's round trip for the browser app. Parity disables
 * that artificial delay; explicit MockTiming holds still control request ordering.
 */
export function createDevMockTauriClient({ latencyMs = globalThis.__kubecoveParityNoLatency ? 0 : 35 }: { latencyMs?: number } = {}): TauriClient {
	return {
		createChannel: createMockChannel,
		invoke: async <T, Args extends object = object>(
			cmd: string,
			args?: Args,
		): Promise<T> => {
			if (latencyMs > 0) await delay(latencyMs);
			await beforeCoverageRead(cmd);
			const liveHandler = liveSessionHandlers.get(cmd);
			if (liveHandler && args) {
				// SAFETY: live-session commands come only from their typed wrappers, which pass the
				// LiveSessionArgs fields for that command and own result T. Live channels carry a
				// different message contract than MockArgs.channel, so they skip readMockArgs.
				return (await liveHandler(args as LiveSessionArgs)) as T;
			}
			const handler = findMockHandler(cmd);
			if (!handler) throw new Error(`No browser dev mock for command: ${cmd}`);
			// SAFETY: caller's typed wrapper owns result T; each mock handler mirrors that command.
			return await mockTiming.read(cmd, readMockArgs(args), async () => pageReadResult(cmd, await handler(readMockArgs(args)))) as T;
		},
	};
}

declare global { var __kubecoveParityKubeconfigSources: KubeconfigSourcesSummary | undefined; }
// The page's kubeconfig settings, so saved values read back like the desktop settings file.
// The parity driver seeds stored settings before a reload, as the desktop reads its file at startup.
// The seeded summary carries a key derived from its paths, so the base key stays the default's.
const kubeconfigSource = { ...source, ...globalThis.__kubecoveParityKubeconfigSources, sourceKey: source.sourceKey };
const kubeconfigSummary = () => ({ ...kubeconfigSource, sourceKey: kubeconfigSourceKeyMock(kubeconfigSource) });
const kubeconfigSources = () => shellKubeconfigSourcesRead(kubeconfigSummary());

const argoHandlers = argoMockHandlers(genericYaml);
const argoRecovery = argoRecoveryHandlers(argoHandlers);
const handlers = {
	remote_connect: (args) => connectRemoteMock(args.serverUrl ?? "", args.token ?? ""),
	remote_disconnect: disconnectRemoteMock,
	remote_sign_in: signInRemoteMock,
	remote_cancel_sign_in: cancelSignInRemoteMock,
	remote_sign_in_link: signInLinkRemoteMock,
	remote_start_new_session: startNewSessionRemoteMock,
	remote_sign_out: signOutRemoteMock,
	remote_sign_out_everywhere: signOutEverywhereRemoteMock,
	...accountMockHandlers,
	remote_connection_status: remoteMockStatus,
	remote_invoke: (args): MockResult | Promise<MockResult> => {
		if (!remoteMockStatus()?.connected) throw new Error("Selected remote server is disconnected");
		const handler = findMockHandler(args.command ?? "");
		if (!handler) throw new Error("Unknown controlled remote command");
		// Scripted holds apply to the routed command, as they do in the native fixture.
		const routed = readMockArgs(args.args ?? {});
		return mockTiming.read(args.command ?? "", routed, () => handler(routed));
	},
	get_kubeconfig_sources: kubeconfigSources,
	set_kubeconfig_env_var: (args) => {
		kubeconfigSource.kubeconfigEnvVar = args.envVar?.trim() || "KUBECONFIG";
		return kubeconfigSources();
	},
	set_show_kubeconfig_source_labels: (args) => {
		kubeconfigSource.showSourceLabels = Boolean(args.show);
		return kubeconfigSources();
	},
	pick_kubeconfig_paths: () => {
		const path = selectedDialogPath();
		if (path && !kubeconfigSource.paths.some((entry) => entry.path === path)) kubeconfigSource.paths = [...kubeconfigSource.paths, { path }];
		return kubeconfigSources();
	},
	save_workspace_export_json: (args) => saveWorkspaceMock(String(args.content)),
	pick_workspace_import_json: selectedWorkspaceFile,
	add_kubeconfig_paths: (args) => {
		addKubeconfigPathsMock(kubeconfigSource, args.paths);
		return kubeconfigSummary();
	},
	remove_kubeconfig_path: (args) => {
        kubeconfigSource.paths = kubeconfigSource.paths.filter((entry) => entry.path !== args.path);
        return kubeconfigSources();
    },
	reorder_kubeconfig_paths: (args) => {
		reorderKubeconfigPathsMock(kubeconfigSource, args.paths);
		return kubeconfigSummary();
	},
	list_kube_contexts: () => shellRead("contexts", kubeContextsMock(mockContexts, kubeconfigSource)),
	list_namespaces: () => shellRead("namespaces", namespaces),
	list_resource_kinds: (args) => shellRead("kinds", args.clusterContext === "docker-desktop" ? [] : customResourceKinds(args.clusterContext)),
	list_present_custom_resource_kinds: (args) =>
		args.clusterContext === "docker-desktop" ? [] : presentCustomResourceKinds(args?.namespaces, args?.clusterContext),
	list_resources: (args) => filterResources(args?.kind, args?.namespace ?? undefined, args?.clusterContext),
	get_request_path: (args) => mockCase(args)?.path ?? requestPathMock(args),
	list_stateful_set_revisions: (args): StatefulSetRevisions => {
		const forbidden = args.clusterContext !== "mock-dev";
		if (args.name !== "ledger" || args.namespace !== "tenant-ledger") throw new Error("Unknown StatefulSet");
		return {
			currentRevision: "ledger-765d9c",
			updateRevision: forbidden ? null : "ledger-87bbc6",
			truncated: false,
			forbidden,
			revisions: forbidden ? [] : [
				{ name: "ledger-87bbc6", revision: "12", createdAt: now, images: "ledger: example/ledger:1.2\nproxy: registry.example.internal/platform/payments/ledger/sidecars/telemetry-proxy@sha256:1e98caf91e98caf91e98caf91e98caf91e98caf91e98caf91e98caf91e98caf9" },
				{ name: "ledger-765d9c", revision: "11", createdAt: "2026-06-28T09:30:00Z", images: "ledger: example/ledger:1.1" },
				{ name: "ledger-b53130", revision: "10", createdAt: "2026-06-27T09:30:00Z", images: "ledger: example/ledger:1.0" },
				{ name: "ledger-3c184a", revision: "9", createdAt: "2026-06-26T09:30:00Z", images: "ledger: example/ledger:0.9" },
				{ name: "ledger-cf5536", revision: "8", createdAt: "2026-06-25T09:30:00Z", images: "ledger: example/ledger:0.8" },
			],
		};
	},
	list_deployment_revisions: (args) =>
		[emptyTemplateRevisions, operationsRevisions].find((item) => item.name === args?.name && item.namespace === args?.namespace)?.revisions ?? deploymentRevisions,
	...operationMockHandlers,
	list_dynamic_resources: (args) => filterResources(args?.resourceKind?.kind, args?.namespace ?? undefined, args?.clusterContext),
	list_resource_scope: (args) => {
        shellRead("resources", []);
        if (args.clusterContext === "docker-desktop" && args.requests?.some((request) => request.resourceKind)) {
            throw { kind: "notFound", message: "404 page not found" };
        }
        if (failedWorkspaceContext && args.clusterContext === failedWorkspaceContext) throw new Error("Context unavailable");
        const held = heldWorkspaceContext && heldWorkspaceContext.context === args.clusterContext ? heldWorkspaceContext.released : undefined;
        const read = () => {
            const { completed, forbidden } = shellScopeRequests<ResourceListRequest>(args?.requests ?? []);
            return {
                resources: shellWithoutRemoved(listScope(completed, args?.clusterContext)),
                completedRequests: completed,
                // Read with the rows it describes, so a held read keeps its version.
                resourceVersions: completed.map((request) => ({ request, resourceVersion: mockListVersion() })),
                failures: forbidden.map((request) => ({ clusterContext: args?.clusterContext ?? "mock-dev", request, error: { kind: "forbidden", message: forbiddenListMessage(request.kind) } })),
            };
        };
        return held ? held.then(read) : read();
    },
	get_delivery_trace: (args) => mockCase({ ...args.target, clusterContext: args.clusterContext })?.delivery ?? coverageDelivery(deliveryTraceMock(args)),
	get_resource_profile: resourceProfileMock,
	get_source_consumers: sourceConsumersMock,
	get_resource_compare_side: (args) => mockCompareSide(args, mockContexts.some((context) => context.name === args.clusterContext)
		? shellWithoutRemoved(filterResources(args.kind, args.namespace ?? undefined, args.clusterContext))
		: []),
	get_rollout_diagnosis: (args) => mockCase(args)?.rollout ?? coverageRollout(args),
	get_storage_diagnosis: (args) => mockCase(args)?.storage ?? mockStorageDiagnosis(args, filterResources(args.kind, args.namespace ?? undefined, args.clusterContext)),
	get_resource_yaml: (args) => builtInYamlFor(args),
	get_resource_details: (args) => mockCase(args)?.details ?? coverageDetails(withDetailStatusFixture(detailsFor(args))),
	get_workload_diagnosis: workloadDiagnosis,
	get_dynamic_resource_details: (args) => withFluxOperationIdentity(withDetailStatusFixture(detailsFor(args))),
	prepare_yaml_apply: (args) => coverageYamlPreview(args?.request?.forceConflicts, applyPreview(args)),
	apply_yaml: unavailable("YAML apply is unavailable in browser mock mode."),
	lint_kubernetes_yaml: (args) => lintMockYaml(args.request),
	get_gateway_inspection: gatewayInspectionFor,
	list_workspace_events: workspaceEventsFor,
	list_resource_events: (args) => { const item = mockCase(args); return item ? item.events ?? [] : eventsFor(args); },
	list_resource_topology: (args) => coverageTopology(shellTopology(topologyFor(args))),
	refresh_resource_cache: () => ({ clearedEntries: 1 }),
	start_resource_watch: (args) => registerMockWatch({ channel: args.channel, context: args.clusterContext ?? "mock-dev", keys: args.keys, unavailable: failedWorkspaceContext !== undefined && (args.clusterContext ?? "mock-dev") === failedWorkspaceContext }),
	start_resource_event_watch: (args) => registerMockWatch({ channel: args.channel, context: args.clusterContext ?? "mock-dev", kind: args.kind, name: args.name, namespace: args.namespace }),
	start_pod_log_stream: (args) => startLogStream(args?.channel, false, args?.request?.batchLines === true, args?.request),
	start_aggregated_log_stream: (args) => args.request?.targetKind === "StatefulSet"
		? startStatefulSetLogs(args)
		: startLogStream(args?.channel, true, args?.request?.batchLines === true, args?.request),
	select_log_sources: (args) => args.selection !== undefined && selectLogPods(args.streamId ?? "", args.selection),
	stop_stream: (args) => {
		const id = args.streamId ?? args.id ?? "";
		if (!id.startsWith("mock-logs-")) return stopMockWatch(id);
		if (!activeLogStreams.delete(id)) return false;
		stopCoverageLogStream(id);
		stopLogPods(id);
		return true;
	},
    list_port_forwards: () => coverageSessions(listMockForwards()),
    list_pod_exec_sessions: () => coverageSessions(listMockExecs()),
	get_app_usage_metrics: () => usage(),
	list_resource_metrics: () => metrics(),
	...argoHandlers,
	...deliveryListHandlers(argoHandlers),
	...argoRecovery,
	...fluxOperationHandlers,
	...areaHandlers,
	...fluxRecoveryHandlers(argoRecovery),
	get_gitops_controller_health: (args) => gitOpsControllerHealthMock(args.clusterContext),
	reveal_secret_data_value: () => "c2VjcmV0",
	list_helm_releases: (args) => coverageHelm({ releases: operationReleasesFor(args?.clusterContext), warnings: [] } satisfies HelmReleaseList),
	get_helm_release_details: (args) => helmDetails(args),
	get_helm_release_reconciliation: (args) => helmReconciliation(args),
	list_rbac_inspection: (args) => coverageRbac(rbacInspectionMock(args?.clusterContext)),
	review_rbac_access: (args) => rbacReviewMock(args),
	list_incident_cockpit: (args) => coverageIncidents(incidents(args?.clusterContext)),
	set_backend_diagnostics_enabled: () => true,
	get_backend_diagnostics: () => [] satisfies BackendDiagnosticEvent[],
	get_backend_cache_diagnostics: () => [],
	clear_backend_diagnostics: () => undefined,
	cancel_backend_requests: (args) => ({ cancelled: mockTiming.cancelScope(args.cancelScope ?? "") }),
	cancel_workspace_requests: () => ({
		cancelledRequests: mockTiming.cancelAll(),
		cancelledLoads: 0,
		clientGeneration: 1,
	}),
} satisfies Record<string, MockHandler>;

function findMockHandler(command: string): MockHandler | undefined {
	return Object.entries(handlers).find(([registeredCommand]) => registeredCommand === command)?.[1];
}

function resourcesForCluster(cluster = "mock-dev"): ResourceSummary[] {
	const rows = cluster === "docker-desktop" ? dockerResources : cluster === "admin@solid-k8s" ? [...resources, ...solidOnlyResources] : resources;
	return [...rows, ...declaredColumnRows(cluster), ...gatewayRows(cluster), ...mockCaseRows(cluster)].map((row) => ({ ...row, cluster }));
}


function filterResources(kindName?: string, namespace?: string, cluster?: string): ResourceSummary[] {
	return liveResources(resourcesForCluster(cluster)).filter((row) => (!kindName || row.kind === kindName) && (!namespace || row.namespace === namespace));
}

function listScope(requests: ResourceListRequest[] = [], cluster = "mock-dev"): ResourceSummary[] {
	const rows = liveResources(resourcesForCluster(cluster));
	if (requests.length === 0) return rows;
	const seen = new Set<string>();
	return requests.flatMap((request) => {
		const resourceKind = "resourceKind" in request ? request.resourceKind : undefined;
		const kindName = resourceKind ? resourceKind.kind : request.kind;
		// A discovered kind lists its own API version, as the backend's dynamic read does.
		const apiVersion = resourceKind?.apiVersion;
		return rows.filter((row) => (!kindName || row.kind === kindName) && (!apiVersion || !row.apiVersion || row.apiVersion === apiVersion) && (!request.namespace || row.namespace === request.namespace)).filter((row) => {
			const key = `${row.kind}:${row.namespace ?? ""}:${row.name}`;
			if (seen.has(key)) return false;
			seen.add(key);
			return true;
		});
	});
}

function resourceFromArgs(args: MockArgs): ResourceSummary {
	const rows = resourcesForCluster(args?.clusterContext);
	const dynamicKind = args?.resourceKind?.kind;
	const kind = args?.kind ?? dynamicKind;
	const match = rows.find((row) => row.kind === kind && row.name === args?.name && (args?.namespace === undefined || row.namespace === args.namespace));
	if (match) return match;
	if (kind === "EndpointSlice") return endpointSliceRow(args, rows);
	const listed = deliveryListObject(args);
	if (listed) return listed;
	if (kind === "Application" && args?.name !== undefined) {
		const summary = argoApplicationSummary(args.name, args.namespace);
		if (summary) return summary;
	}
	return deliveryObject(args.clusterContext, kind, args.namespace, args.name)
		?? sourceConsumerObject(args.clusterContext, kind, args.namespace, args.name)
		?? fluxAutomationRow(kind, args?.name) ?? gitOpsControllerRow(args.clusterContext, kind, args.namespace, args.name)
		?? profileObjects.find((row) => row.kind === kind && row.namespace === (args.namespace ?? null) && row.name === args.name) ?? rows[0];
}

function detailsFor(args: MockArgs): ResourceDetailsFull {
	const summary = withMockIdentity(resourceFromArgs(args));
	const yaml = yamlFor(args);
	return {
		summary,
		yaml: args.yamlEncoding === "kyaml" ? formatYamlDocument(yaml, "kyaml") : yaml,
		metadata: {},
		status: summary.name === evictedWorkerName ? evictedWorkerStatus : {},
	};
}

// Mirrors the Rust YAML command, which serves only built-in kinds.
function builtInYamlFor(args: MockArgs): string {
	const row = resourceFromArgs(args);
	if (row.dynamic) throw new Error(`unsupported resource kind: ${row.kind}`);
	let yaml = yamlFor(args);
	if (row.kind === "Deployment" && row.name === "payments-api") {
		const clean = args.yamlViewMode === "applyClean";
		const document = {
			apiVersion: "apps/v1", kind: row.kind,
			metadata: {
			    name: row.name, namespace: row.namespace, labels: { "kubecove.dev/mock": "true" },
			    ...(!clean && { uid: "mock-yaml-uid", resourceVersion: "7" }),
			},
			spec: {},
			...(!clean && { status: { replicas: 2 } }),
		};
		yaml = stringify(document);
	}
	return args?.yamlEncoding === "kyaml" ? formatYamlDocument(yaml, "kyaml") : yaml;
}

function yamlFor(args: MockArgs): string {
	const row = resourceFromArgs(args);
	const kedaHpa = kedaHpaDocument(row);
	if (kedaHpa) return stringify(kedaHpa);
	if (row.kind === "HorizontalPodAutoscaler" && row.apiVersion === "autoscaling/v2") {
		const catalog = row.namespace === "tenant-catalog" && row.name === "catalog";
		return stringify({
			apiVersion: row.apiVersion, kind: row.kind, metadata: { name: row.name, namespace: row.namespace, uid: row.uid },
			spec: {
				scaleTargetRef: { apiVersion: "apps/v1", kind: "Deployment", name: catalog ? "catalog" : "payments-api" },
				minReplicas: 2, maxReplicas: catalog ? 3 : 8,
				metrics: [{ type: "Resource", resource: { name: "cpu", target: { type: "Utilization", averageUtilization: catalog ? 80 : 75 } } }],
			},
			status: { currentReplicas: 2, desiredReplicas: catalog ? 2 : 4 },
		});
	}
	if (row.kind === "EndpointSlice") return stringify(endpointSliceDocument(row));
	const budget = budgetDocument(row, args?.yamlViewMode === "applyClean");
	if (budget) return stringify(budget);
	if (row.kind === "NetworkPolicy") return stringify({
		apiVersion: row.apiVersion, kind: row.kind, metadata: { name: row.name, namespace: row.namespace, uid: row.uid },
		spec: { podSelector: {}, policyTypes: ["Ingress", "Egress"] },
	});
    if (row.kind === "Secret") return stringify({ apiVersion: "v1", kind: "Secret", metadata: { name: row.name, namespace: row.namespace }, data: { token: "REDACTED" } });
    if (row.namespace === "payments" && row.kind === "Pod" && row.name.startsWith("payments-api-")) return stringify({ apiVersion: "v1", kind: "Pod", metadata: { name: row.name, namespace: row.namespace, labels: { app: "payments-api" } }, spec: paymentsPodSpec });
    if (row.namespace === "payments" && row.kind === "ConfigMap" && row.name === "payments-api-config") return stringify({ apiVersion: "v1", kind: "ConfigMap", metadata: { name: row.name, namespace: row.namespace }, ...paymentsConfig });
    if (row.namespace === "payments" && row.kind === "Service" && row.name === "payments-api") return stringify({ apiVersion: "v1", kind: "Service", metadata: { name: row.name, namespace: row.namespace }, spec: { selector: { app: "payments-api" }, ports: [{ name: "http", port: 80, targetPort: 8080, protocol: "TCP" }] } });
    if (row.namespace === "platform" && row.kind === "Service" && row.name === "metrics-gateway") return stringify({ apiVersion: "v1", kind: "Service", metadata: { name: row.name, namespace: row.namespace }, spec: { type: "ExternalName", externalName: "metrics.example.com" } });
	const app = row.kind === "Application" ? inventoryApplication(row.name, row.namespace) : undefined;
	if (app) return argoRecoveryApplicationYaml(app.name) ?? argoApplicationYaml(app);
	if (row.name === evictedWorkerName) return `${genericYaml(row.kind, row.name, row.namespace, row.apiVersion)}${stringify({ status: evictedWorkerStatus })}`;
	return genericYaml(row.kind, row.name, row.namespace, row.apiVersion);
}


function genericYaml(kindName: string, name: string, namespace?: string | null, apiVersion = "v1"): string {
	const ns = namespace ? `  namespace: ${namespace}\n` : "";
	return `apiVersion: ${apiVersion}\nkind: ${kindName}\nmetadata:\n  name: ${name}\n${ns}  labels:\n    kubecove.dev/mock: "true"\nspec: {}\n`;
}

function applyPreview(args: MockArgs): YamlApplyPreview {
	const request = args?.request;
	return {
		target: { clusterContext: request?.clusterContext ?? "mock-dev", kind: request?.kind ?? "Deployment", name: request?.name ?? "payments-api", namespace: request?.namespace },
		currentYaml: request?.yaml ?? genericYaml("Deployment", "payments-api", "payments", "apps/v1"),
		dryRunYaml: `${request?.yaml ?? genericYaml("Deployment", "payments-api", "payments", "apps/v1")}# dry-run: browser mock\n`,
		uid: "mock-yaml-uid",
		resourceVersion: "7",
	};
}

function eventsFor(args: MockArgs): ResourceEventSummary[] {
    const scripted = liveEvents(args.kind, args.name);
    if (scripted) return scripted;
	const row = resourceFromArgs(args);
	if (row.name === evictedWorkerName || row.kind === "EndpointSlice") return [];
	return [
		{ eventType: "Warning", reason: "Unhealthy", message: `${row.kind}/${row.name} failed a readiness probe in mock data.`, count: row.health === "healthy" ? 0 : 3, lastSeen: "2m ago", lastSeenAt: now, source: "kubelet", namespace: row.namespace },
		{ eventType: "Normal", reason: "Pulled", message: "Container image already present on machine.", count: 5, lastSeen: "8m ago", lastSeenAt: now, source: "kubelet", namespace: row.namespace },
	];
}

function topologyFor(args: MockArgs): ResourceTopology {
	const cluster = args?.clusterContext ?? "mock-dev";
	const namespaces = new Set(args?.namespaces ?? []);
	const mode = args?.mode === "networkFlow" ? "networkFlow" : "ownership";
	const rows = liveResources(resourcesForCluster(cluster));
	return mode === "networkFlow"
		? networkTopology(cluster, namespaces, rows)
		: ownershipTopology(cluster, namespaces, rows);
}

function metrics(): ResourceMetricsSummary {
	const podMetrics = resources
		.filter((row) => row.kind === "Pod")
		.flatMap((row) => (row.metrics ? [row.metrics] : []));
	const workloads = resources.flatMap((row) => (row.metrics ? [row.metrics] : []));
	return { cluster: "mock-dev", availability: { status: "available" }, pods: podMetrics, nodes: [{ kind: "Node", cluster: "mock-dev", name: "dev-control-plane", namespace: null, cpuMillicores: 620, memoryBytes: 2_400_000_000, sampledAt: now, sourcePods: [] }], workloads, warnings: [] };
}

function usage(): AppUsageMetrics {
	const memory = { wssBytes: null, rssBytes: 388_000_000, pssBytes: 301_000_000 };
	return { cpuPercent: 3.8, memory, workingSetWindowMs: null, processCount: 3, sampledAt: now, breakdown: [{ label: "KubeCove browser mock", description: "Bun tab with fake Tauri responses", cpuPercent: 3.8, memory, processCount: 3, children: [] }] };
}

function helmReleaseFromArgs(args: MockArgs): HelmReleaseSummary {
	return operationReleasesFor(args?.clusterContext).find((release) => release.storageName === args?.storageName && release.namespace === args?.namespace) ?? helmReleases[0];
}

function helmDetails(args: MockArgs): HelmReleaseDetails {
	const summary = helmReleaseFromArgs(args);
	const manifestResources = summary.name === "operations"
		? deleteItems(summary.name, summary.namespace).map(({ target }) => target)
		: summary.name === "grafana"
			? [{ apiVersion: "apps/v1", kind: "Deployment", name: "grafana", namespace: "monitoring" }, { apiVersion: "v1", kind: "Service", name: "grafana", namespace: "monitoring" }, { apiVersion: "networking.k8s.io/v1", kind: "Ingress", name: "grafana", namespace: "monitoring" }]
			: [{ apiVersion: "apps/v1", kind: "Deployment", name: "metrics-gateway", namespace: "platform" }, { apiVersion: "v1", kind: "Service", name: "metrics-gateway", namespace: "platform" }, { apiVersion: "v1", kind: "PersistentVolumeClaim", name: "metrics-gateway-cache", namespace: "platform" }, { apiVersion: "helm.toolkit.fluxcd.io/v2", kind: "HelmRelease", name: "metrics-gateway", namespace: "flux-system" }];
	return { summary, yaml: genericYaml("Secret", summary.storageName, summary.namespace), metadata: { labels: { owner: "helm", name: summary.name } }, valuesSummary: { hasValues: true, topLevelKeys: ["replicaCount", "image", "service", "resources"], valueCount: 8 }, manifestSummary: { resourceCount: manifestResources.length, resources: manifestResources, truncated: false }, release: { name: summary.name } };
}

function helmReconciliation(args: MockArgs): HelmReleaseReconciliation {
	const summary = helmReleaseFromArgs(args);
	const live = resourcesForCluster(summary.cluster);
	// The operations fixture has its own live objects outside the general resource inventory.
	if (summary.name === "operations") {
		const resources: HelmReconciliationResource[] = deleteItems(summary.name, summary.namespace).map(({ target }) => ({
			...target, status: "tracked", statusMessage: "Tracked in mock Helm release", inManifest: true, explicitHelmLabel: true,
		}));
		return { summary, totals: { tracked: resources.length, unlabeledLive: 0, missing: 0, labelOnly: 0, unavailable: 0 }, resources, warnings: [] };
	}
	const manifest = helmDetails(args).manifestSummary.resources;
	const releaseResources = live.filter((row) => row.helmRelease === summary.name && manifest.some((resource) =>
		resource.kind === row.kind && resource.name === row.name && resource.namespace === row.namespace));
	if (summary.name !== "metrics-gateway") {
		return { summary, totals: { tracked: releaseResources.length, unlabeledLive: 0, missing: 0, labelOnly: 0, unavailable: 0 }, resources: releaseResources.map((row) => ({ apiVersion: row.apiVersion, kind: row.kind, namespace: row.namespace ?? undefined, name: row.name, status: "tracked", statusMessage: "Tracked in mock Helm release", inManifest: true, explicitHelmLabel: true, liveResource: row })), warnings: [] };
	}
	const tracked: HelmReconciliationResource[] = releaseResources.map((row) => ({ apiVersion: row.apiVersion, kind: row.kind, namespace: row.namespace ?? undefined, name: row.name, status: "tracked", statusMessage: "Tracked in mock Helm release", inManifest: true, explicitHelmLabel: true, liveResource: row }));
	const ciliumSecret = live.find((row) => row.kind === "Secret" && row.name === "sh.helm.release.v1.cilium.v2");
	return { summary, totals: { tracked: tracked.length, unlabeledLive: 1, missing: 1, labelOnly: 0, unavailable: 0 }, resources: tracked.concat([{ apiVersion: "v1", kind: "ConfigMap", namespace: "platform", name: "metrics-gateway-dashboard", status: "missing", statusMessage: "Manifest resource is not present in mock live state.", inManifest: true, explicitHelmLabel: false }, { apiVersion: "v1", kind: "Secret", namespace: "kube-system", name: "sh.helm.release.v1.cilium.v2", status: "unlabeledLive", statusMessage: "Live Helm storage Secret is outside the selected release manifest.", inManifest: false, explicitHelmLabel: false, liveResource: ciliumSecret }]), warnings: [] };
}

function incidents(cluster = "mock-dev"): IncidentCockpitSummary {
	const items = resourcesForCluster(cluster).filter((row) => ["degraded", "attention", "restarted"].includes(row.health)).map((resource) => {
		const severity: IncidentSeverity = resource.health === "degraded" ? "degraded" : resource.health === "restarted" ? "restarted" : "attention";
		const warningEvents = eventsFor({ kind: resource.kind, name: resource.name, namespace: resource.namespace }).filter((event) => event.eventType === "Warning");
		return { resource: { ...resource, cluster }, severity, signals: [{ kind: resource.kind, label: resource.status ?? resource.health, message: `${resource.name} needs attention in mock data.`, source: "browser mock", lastSeenAt: now }], warningEventCount: warningEvents.length, latestSignalAt: now, latestWarningEvent: warningEvents[0] };
	});
	return { cluster, generatedAt: now, requestedScope: [], items, warnings: [] };
}

let nextLogStream = 0;
const activeLogStreams = new Set<string>();

function logStreamId() {
	const id = `mock-logs-${++nextLogStream}`;
	activeLogStreams.add(id);
	return id;
}

function withinLogRange(stamp: string, range: MockLogOptions["timeRange"]) {
	const time = Date.parse(stamp);
	return !range || (time >= Date.parse(range.start) && time < Date.parse(range.end));
}

function startStatefulSetLogs({ request, channel }: MockArgs): string {
	if (request?.targetName !== "ledger" || request.namespace !== "tenant-ledger") throw new Error("Unknown StatefulSet");
	const streamId = logStreamId();
	if (logPodsScripted()) { startLogPods(streamId, request, (message) => send(channel, message)); return streamId; }
	const source = { podName: "ledger-0", container: "ledger" };
	const line = `2026-06-29T10:00:00Z ${request.clusterContext === "mock-dev" ? "ledger-0 ready" : "ledger-0 standby"}`;
	send(channel, { type: "started", streamId, label: "StatefulSet logs" });
	send(channel, { type: "status", streamId, status: "connected", message: "Streaming 1 pod container" });
	const range = request.timeRange;
	const stamp = line.split(" ", 1)[0];
	const fresh = request.sinceSeconds === undefined ||
		Date.parse(stamp) >= Date.parse("2026-06-29T10:10:00Z") - request.sinceSeconds * 1000;
	if (request.tailLines !== 0 && fresh && withinLogRange(stamp, range)) {
		send(channel, request.batchLines ? { type: "logLines", streamId, lines: [line], source } : { type: "logLine", streamId, line, source });
	}
	if (range) send(channel, { type: "stopped", streamId });
	return streamId;
}

function startLogStream(
	channel: Pick<StreamChannel<StreamMessage>, "onmessage"> | undefined,
	aggregate = false,
	batchLines = false,
	request: MockLogOptions = {},
): string {
	const streamId = logStreamId();
	const controlled = coverageLogs(request, streamId);
	if (controlled) { registerCoverageLogStream(streamId, (message) => send(channel, message)); for (const message of controlled) send(channel, message); return streamId; }
	send(channel, { type: "started", streamId, label: aggregate ? "Mock aggregate logs" : "Mock pod logs" });
	send(channel, { type: "status", streamId, status: "connected", message: aggregate ? "Streaming 2 pod containers" : "Mock log stream connected" });
	const sources = aggregate
		? [
				{ podName: "payments-api-background-reconciliation-worker-primary-7db7c9c9d4", container: "payments-ledger-reconciliation-and-notification-processor" },
				{ podName: "payments-api-7db7c9c9d4-zl6pd", container: "app" },
			]
		: [undefined];
	const lines = request.previous
		? ["2026-06-29T09:59:00Z previous instance started", "2026-06-29T09:59:58Z error previous instance terminated"]
		: request.container === "export"
		? ["2026-06-29T01:05:00Z export of the nightly report started", "2026-06-29T01:08:38Z warning memory use is close to the container limit"]
		: ["2026-06-29T10:00:00Z boot payments-api", "2026-06-29T10:00:02Z handled GET /healthz 200", "2026-06-29T10:00:04Z warning downstream retry budget at 82%"];
	const tail = request.tailLines ?? 200;
	for (const [index, line] of lines.entries()) {
		if (index < lines.length - tail) continue;
		const stamp = line.split(" ", 1)[0];
		if (!withinLogRange(stamp, request.timeRange)) continue;
		const source = sources[index % sources.length];
		send(channel, batchLines
			? { type: "logLines", streamId, lines: [line], source }
			: { type: "logLine", streamId, line, source });
	}
	if (request.previous || request.timeRange) send(channel, { type: "stopped", streamId });
	return streamId;
}

function send(
	channel: Pick<StreamChannel<StreamMessage>, "onmessage"> | undefined,
	message: StreamMessage,
): void {
	setTimeout(() => {
		if (activeLogStreams.has(message.streamId)) channel?.onmessage?.(message);
	}, 10);
}

function unavailable(message: string): MockHandler {
	return () => {
		throw new Error(message);
	};
}

function delay(ms: number): Promise<void> {
	return new Promise((resolve) => setTimeout(resolve, ms));
}
