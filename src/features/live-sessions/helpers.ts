import { normalizeKubeconfigEnvVar } from "@/lib/settings";
import { isRecord, isString } from "@/lib/type-guards";
import type {
	PodExecSessionSummary,
	PortForwardRequest,
	PortForwardScheme,
	PortForwardSessionSummary,
	ResourceSummary,
} from "@/lib/types";
import type { SavedPortForward } from "@/lib/workspaces";

export function portForwardErrorMessage(cause: unknown): string {
	if (cause instanceof Error) return cause.message;
	if (isString(cause)) return cause;
	if (isRecord(cause) && isString(cause.message)) {
		return cause.message;
	}
	return "Unknown error";
}

export function podPortNameScheme(name?: string | null): PortForwardScheme | undefined {
	const protocol = name?.split("-")[0];
	if (protocol === "http" || protocol === "https") return protocol;
}

// Legacy sessions can still use the matching Pod's port name before numeric defaults.
export function podPortScheme(port: number, name?: string | null): PortForwardScheme | undefined {
	const named = podPortNameScheme(name);
	if (named) return named;
	if (port === 443 || port === 8443) return "https";
	if ([80, 3000, 8000, 8080].includes(port)) return "http";
}

export function portForwardLocalUrl(session: PortForwardSessionSummary): string {
	return session.localUrl || `${session.browserScheme ?? "http"}://${session.localAddress}:${session.localPort}`;
}

/** Names one forward's button. The local URL tells apart forwards that share a target. */
export function portForwardControlName(operation: string, session: PortForwardSessionSummary): string {
	return `${operation} ${session.namespace}/${session.targetKind}/${session.targetName}:${session.remotePort} at ${portForwardLocalUrl(session)}`;
}

/** Names one exec session's button. The context tells apart Pods that share a name. */
export function execControlName(operation: string, session: PodExecSessionSummary): string {
	return `${operation} exec session in ${session.namespace}/Pod/${session.podName}, context ${session.clusterContext}`;
}

export function portForwardSessionKey(
	session: Pick<
		PortForwardSessionSummary,
		| "clusterContext"
		| "namespace"
		| "targetKind"
		| "targetName"
		| "remotePort"
		| "localPort"
	>,
): string {
	return [
		session.clusterContext,
		session.namespace,
		session.targetKind,
		session.targetName,
		session.remotePort,
		session.localPort,
	].join(":");
}

export function sortPortForwardSessions(
	sessions: PortForwardSessionSummary[],
): PortForwardSessionSummary[] {
	return [...sessions].sort((a, b) => {
		const targetCompare = portForwardSessionKey(a).localeCompare(
			portForwardSessionKey(b),
		);
		if (targetCompare !== 0) return targetCompare;
		return a.id.localeCompare(b.id);
	});
}

/** A failed session and a port-forward whose listener stopped both need attention. */
export function liveSessionBadgeVariant(status: string | undefined): "destructive" | "outline" {
	return status === "error" || status === "stopped" ? "destructive" : "outline";
}

export function isReusablePortForwardSession(
	session: Pick<PortForwardSessionSummary, "status">,
): boolean {
	return session.status === "listening" || session.status === "connected";
}

// A reconnecting listener still owns its port, even while it cannot open a URL.
export function isReusableSavedForwardSession(session: PortForwardSessionSummary): boolean {
	return session.status === "reconnecting" || isReusablePortForwardSession(session);
}

export function isPortForwardForResource(
	session: PortForwardSessionSummary,
	resource: ResourceSummary,
	kubeconfigSource?: string,
): boolean {
	return (
		portForwardSessionMatchesKubeconfigSource(session, kubeconfigSource) &&
		session.clusterContext === resource.cluster &&
		session.namespace === resource.namespace &&
		session.targetKind === resource.kind &&
		session.targetName === resource.name
	);
}

export function portForwardSessionMatchesKubeconfigSource(
	session: PortForwardSessionSummary,
	kubeconfigSource?: string,
): boolean {
	return session.kubeconfigSourceKey === normalizeKubeconfigSource(kubeconfigSource);
}

export function savedPortForwardLabel(portForward: SavedPortForward): string {
	return (
		portForward.label?.trim() ||
		`${portForward.namespace}/${portForward.serviceName}:${portForward.servicePort}`
	);
}

export function savedPortForwardToRequest(
	portForward: SavedPortForward,
	kubeconfigSource?: string,
): PortForwardRequest {
	return {
		clusterContext: portForward.clusterContext,
		kubeconfigEnvVar: sessionRequestKubeconfigEnvVar(kubeconfigSource),
		namespace: portForward.namespace,
		localPort: portForward.localPort,
		targetKind: "Service",
		targetName: portForward.serviceName,
		remotePort: portForward.servicePort,
	};
}

export function portForwardSessionToRequest(
	session: PortForwardSessionSummary,
): PortForwardRequest {
	return {
		clusterContext: session.clusterContext,
		kubeconfigEnvVar: session.kubeconfigEnvVar,
		namespace: session.namespace,
		localPort: session.localPort,
		targetKind: session.targetKind === "Service" ? "Service" : "Pod",
		targetName: session.targetName,
		remotePort: session.remotePort,
		browserScheme: session.browserScheme,
	};
}

export function savedPortForwardMatchesSession(
	portForward: SavedPortForward,
	session: PortForwardSessionSummary,
	kubeconfigSource?: string,
): boolean {
	return (
		session.targetKind === "Service" &&
		session.targetName === portForward.serviceName &&
		session.clusterContext === portForward.clusterContext &&
		session.namespace === portForward.namespace &&
		session.remotePort === portForward.servicePort &&
		(portForward.localPort === undefined ||
			session.localPort === portForward.localPort) &&
		portForwardSessionMatchesKubeconfigSource(session, kubeconfigSource)
	);
}

export function findSavedPortForwardSession(
	portForward: SavedPortForward,
	sessions: PortForwardSessionSummary[],
	kubeconfigSource?: string,
): PortForwardSessionSummary | undefined {
	let reconnecting: PortForwardSessionSummary | undefined;
	for (const session of sessions) {
		if (!savedPortForwardMatchesSession(portForward, session, kubeconfigSource)) continue;
		if (isReusablePortForwardSession(session)) return session;
		if (session.status === "reconnecting") reconnecting ??= session;
	}
	return reconnecting;
}

export function savedPortForwardLocalPortConflict(
	portForward: SavedPortForward,
	sessions: PortForwardSessionSummary[],
): PortForwardSessionSummary | null {
	if (portForward.localPort === undefined) return null;
	return (
		sessions.find((session) => session.localPort === portForward.localPort) ??
		null
	);
}

export function normalizeKubeconfigSource(source?: string): string {
	if (source?.startsWith("kubeconfigSource=") || source?.startsWith("kubeconfigEnv=")) return source;
	return `kubeconfigEnv=${normalizeKubeconfigEnvVar(source)}`;
}

export function sessionRequestKubeconfigEnvVar(
	source?: string,
): string | undefined {
	if (source?.startsWith("kubeconfigSource=")) return undefined;
	return source?.startsWith("kubeconfigEnv=") ? source.slice("kubeconfigEnv=".length) : source;
}
