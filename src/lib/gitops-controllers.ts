import type { CancellableRequest } from "./cancellation-types";
import { cancellableArg, kubeconfigArg } from "./tauri-args";
import type { TauriClient } from "./tauri-runtime";

export type GitOpsControllerProvider = "argo" | "flux";
export type GitOpsProviderState = "ready" | "degraded" | "incomplete" | "notFound" | "unreadable" | "notInstalled";
export type GitOpsControllerState = "ready" | "degraded" | "scaledToZero" | "unknown";

export interface GitOpsController {
	/** The recognized component, such as `repo-server` or `source-controller`. */
	component: string;
	kind: "Deployment" | "StatefulSet";
	name: string;
	namespace: string;
	uid: string | null;
	readyReplicas: number;
	desiredReplicas: number;
	state: GitOpsControllerState;
	version: string | null;
	versionSource: "imageTag" | "versionLabel" | "digestOnly" | "unavailable";
	/** Null when the controller's Pods could not be read. */
	restarts: number | null;
	/** More Pods matched than were read, so `restarts` is a lower bound. */
	podsPartial: boolean;
	failing: { pod: string; container: string; reason: string }[];
	lastTransition: string | null;
	lastTransitionSource: "deploymentAvailable" | "podReady" | null;
}

export interface GitOpsControllerInstance {
	namespace: string;
	instance: string | null;
	/** Argo CD without an API server or Dex. */
	core: boolean;
	/** Both workload kinds were read here. `absent` stays empty otherwise. */
	complete: boolean;
	controllers: GitOpsController[];
	absent: { component: string; expected: boolean }[];
}

export interface GitOpsReadGap {
	permission: string;
	/** Null means every namespace. */
	namespace: string | null;
	outcome: "denied" | "failed";
}

export interface GitOpsProviderHealth {
	provider: GitOpsControllerProvider;
	state: GitOpsProviderState;
	/** One sentence on what `state` rests on. */
	detail: string;
	instances: GitOpsControllerInstance[];
	servedApis: { group: string; kind: string; versions: string[] }[];
	missingKinds: string[];
	/** Kinds, and `group/version`s beside served kinds, whose discovery did not answer. */
	unknownKinds: string[];
	readGaps: GitOpsReadGap[];
}

export interface GitOpsControllerHealth {
	cluster: string;
	providers: GitOpsProviderHealth[];
}

/** `namespaces` are searched only when listing workloads in every namespace is denied. */
export async function getGitOpsControllerHealth(
	client: TauriClient,
	clusterContext: string,
	namespaces: string[],
	kubeconfigEnvVar?: string,
	cancellable?: CancellableRequest,
): Promise<GitOpsControllerHealth> {
	return client.invoke<GitOpsControllerHealth>("get_gitops_controller_health", {
		clusterContext,
		namespaces,
		...kubeconfigArg(kubeconfigEnvVar),
		...cancellableArg(cancellable),
	});
}
