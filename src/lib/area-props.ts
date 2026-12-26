import type { LogTarget, PathStateDetailTab } from "@/lib/path-state";
import type { TauriClient } from "@/lib/tauri";
import type { ResourceSummary } from "@/lib/types";

/** Opens an object in the resource detail panel. Its `cluster` picks the context. */
export type OpenResource = (resource: ResourceSummary, tab?: PathStateDetailTab, logs?: LogTarget) => void;

/** The connection that a read or a review binds to. */
export interface AreaConnection {
	client: TauriClient;
	context: string;
	/** Passed on to the typed wrappers unchanged. It holds the workspace's kubeconfig source key. */
	kubeconfigEnvVar?: string;
}

/** What a workspace page gets from the shell. */
export interface AreaPageProps extends AreaConnection {
	/** Every workspace context, the primary `context` first. */
	contexts: readonly string[];
	/** The workspace's namespaces. Empty means all namespaces. */
	namespaces: readonly string[];
	/** False until the kubeconfig source is known. Start no read before that. */
	ready: boolean;
	onOpenResource: OpenResource;
}

/** What a section in the resource details gets. `context` is the object's own context. */
export interface AreaDetailProps extends AreaConnection {
	/** The opened object. Its `uid` is the one that the user opened, even after a replacement. */
	target: ResourceSummary;
	/** Another object has this name now. Offer no operation. */
	replaced: boolean;
	/** The details of the opened object already list an ephemeral container. */
	hasEphemeralContainers: boolean;
	/** The Details tab is open. Stop polling when it is not. */
	active: boolean;
	onOpenResource: OpenResource;
}
