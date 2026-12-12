import { normalizeKubeconfigEnvVar } from "@/lib/settings";
import type {
	JsonObject,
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

function isRecord<Value>(value: Value): value is Value & JsonObject {
	return value !== null && !Array.isArray(value) && Object(value) === value;
}

function isString<Value>(value: Value): value is Value & string {
	return String(value) === value;
}

export function podPortScheme(port: number, name?: string | null): PortForwardScheme | undefined {
	const protocol = name?.split("-")[0];
	if (protocol === "http" || protocol === "https") return protocol;
	if (port === 443 || port === 8443) return "https";
	if ([80, 3000, 8000, 8080].includes(port)) return "http";
}

export function portForwardLocalUrl(session: PortForwardSessionSummary): string {
	return session.localUrl || `${session.browserScheme ?? "http"}://${session.localAddress}:${session.localPort}`;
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
	return sessionKubeconfigSource(session) === normalizeKubeconfigSource(kubeconfigSource);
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
		kubeconfigEnvVar: portForwardRequestKubeconfigEnvVar(kubeconfigSource),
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
		sessionKubeconfigSource(session) === normalizeKubeconfigSource(kubeconfigSource) &&
		session.clusterContext === portForward.clusterContext &&
		session.namespace === portForward.namespace &&
		session.targetKind === "Service" &&
		session.targetName === portForward.serviceName &&
		session.remotePort === portForward.servicePort &&
		(portForward.localPort === undefined ||
			session.localPort === portForward.localPort)
	);
}

export function findSavedPortForwardSession(
	portForward: SavedPortForward,
	sessions: PortForwardSessionSummary[],
	kubeconfigSource?: string,
): PortForwardSessionSummary | undefined {
	return sessions.find((session) =>
		savedPortForwardMatchesSession(portForward, session, kubeconfigSource),
	);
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

function normalizeKubeconfigSource(source?: string): string {
	if (source?.startsWith("kubeconfigSource=")) return source;
	return `kubeconfigEnv=${normalizeKubeconfigEnvVar(source)}`;
}

function sessionKubeconfigSource(session: PortForwardSessionSummary): string {
	return (
		session.kubeconfigSourceKey ??
		`kubeconfigEnv=${normalizeKubeconfigEnvVar(session.kubeconfigEnvVar)}`
	);
}

export function portForwardRequestKubeconfigEnvVar(
	source?: string,
): string | undefined {
	return source?.startsWith("kubeconfigSource=") ? undefined : source;
}
