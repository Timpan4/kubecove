import type { TauriClient } from "../../../src/lib/tauri";
import { configureCoverage, coverageHelm, coverageIncidents, coverageNextLog, coverageRbac, coverageSessions, coverageTopology } from "../../../src/lib/tauri-dev-mock-coverage";
import type { HelmReleaseList, IncidentCockpitSummary, PodExecSessionSummary, PortForwardSessionSummary, RbacInspectionSummary, ResourceTopology } from "../../../src/lib/types";
import { parseContract } from "../contract";
import logCorrelation from "../scenarios/log-correlation.json";
import logView from "../scenarios/log-view.json";
import { streamMessages } from "./export-detail-tabs";
import { openedPodUid } from "./export-session-controls";

export async function exportCoverageLogs(client: TauriClient) {
	const cases = [];
	const pod = { clusterContext: "mock-dev", namespace: "payments", podName: "payments-api-7d9c9b7f8d-k2r9p" };
	const target = { ...pod, podUid: await openedPodUid(client, pod.clusterContext, pod.namespace, pod.podName) };
	try {
		for (const script of ["logs-empty", "logs-failed", "logs-options", "logs-long", "logs-words", "logs-stream"]) {
			configureCoverage(script);
			for (const container of ["app", "sidecar"]) for (const tailLines of [200, 2]) for (const sinceSeconds of [undefined, 300]) {
				const request = { ...target, container, tailLines, sinceSeconds, batchLines: true };
				const messages = await streamMessages(client, "start_pod_log_stream", request);
				const started = messages.find((message) => message.type === "started");
				cases.push({ script, request, messages, next: script === "logs-stream" && started ? coverageNextLog(started.streamId) : undefined });
			}
		}
		const overlap = parseContract(logView).scenarios.find(scenario => scenario.id === "logs.local-range-overlap");
		const ranges = overlap?.steps.filter(step => step.action === "expectLogRangeTooltip");
		if (!ranges?.length) throw new Error("Missing overlap range expectations");
		const evidence = parseContract(logCorrelation).scenarios.find(scenario => scenario.id === "logs.correlation.timeline-range")?.steps.find(step => step.action === "expectLogRangeTooltip");
		if (!evidence) throw new Error("Missing timeline range expectation");
		const range = { start: "2026-06-29T10:00:01Z", end: "2026-06-29T10:00:03Z" };
		for (const { script, ...options } of [
			{ script: "logs-failed", container: "app", previous: true },
			{ script: "logs-options", container: "app", previous: true },
			{ script: "logs-options", container: "sidecar", previous: true },
			{ script: "logs-options", container: "app", timeRange: range },
			{ script: "logs-options", container: "app", previous: true, timeRange: range },
			...ranges.map(({ start, end }) => ({ script: "logs-options", container: "app", timeRange: { start, end } })),
			// Logs opened for a period read as many lines as a view keeps.
			{ script: "logs-options", container: "app", tailLines: 1000, timeRange: { start: evidence.start, end: evidence.end } },
		]) {
			configureCoverage(script);
			const request = { ...target, tailLines: 200, batchLines: true, ...options };
			const messages = await streamMessages(client, "start_pod_log_stream", request);
			cases.push({ script, request, messages });
		}
	} finally { configureCoverage("base"); }
	return cases;
}

export async function exportCoverage(client: TauriClient, base: { helm: HelmReleaseList; rbac: RbacInspectionSummary; incidents: IncidentCockpitSummary; topology: ResourceTopology; sessions: { portForwards: PortForwardSessionSummary[]; execSessions: PodExecSessionSummary[] } }) {
	const responses: Record<string, Record<string, { result?: object; error?: string }>> = {};
	try {
	for (const script of ["empty", "partial", "failed", "many", "foreign", "enrichment-failed", "attention-only", "stop-failed", "stop-pending-empty", "start-pending-empty"]) {
			configureCoverage(script);
			const entries: Record<string, { result?: object; error?: string }> = {};
			for (const command of ["list_resource_topology", "list_helm_releases", "get_helm_release_details", "list_rbac_inspection", "list_incident_cockpit", "get_kubeconfig_sources", "set_kubeconfig_env_var", "list_port_forwards", "list_pod_exec_sessions"]) {
				try { entries[command] = { result: await client.invoke<object>(command, { clusterContext: "mock-dev", namespaces: [], requests: [], name: "metrics-gateway", namespace: "platform", envVar: "KUBECONFIG" }) }; }
				catch (error) { entries[command] = { error: error instanceof Error ? error.message : String(error) }; }
			}
			if (script === "enrichment-failed" || script === "stop-failed") {
				const command = script === "stop-failed" ? "stop_port_forward" : "get_resource_details";
				try { await client.invoke(command, { sessionId: "mock-pf-grafana", clusterContext: "mock-dev", kind: "Pod", name: "operations-crashloop-7f468cd8b8-lab01", namespace: "operations" }); }
				catch (error) { entries[command] = { error: error instanceof Error ? error.message : String(error) }; }
			}
			responses[script] = entries;
			if (script !== "failed") {
				// The mock picks a release by storage name, which this request has no value for, so a
				// successful answer is the first release's details. No script changes successful
				// details, so the per-release fixture answers each selection instead.
				if (entries.get_helm_release_details?.result) delete entries.get_helm_release_details;
				entries.list_helm_releases = { result: coverageHelm(base.helm) };
				entries.list_rbac_inspection = { result: coverageRbac(base.rbac) };
				entries.list_incident_cockpit = { result: coverageIncidents(base.incidents) };
				if (script !== "enrichment-failed") entries.list_resource_topology = { result: coverageTopology(base.topology) };
				entries.list_port_forwards = { result: coverageSessions(base.sessions.portForwards) };
				entries.list_pod_exec_sessions = { result: coverageSessions(base.sessions.execSessions) };
			}
		}
	} finally { configureCoverage("base"); }
	return responses;
}
