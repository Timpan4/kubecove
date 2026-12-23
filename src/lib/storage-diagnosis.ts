import { cancellableArg, kubeconfigArg } from "./tauri-args";
import type { TauriClient } from "./tauri-runtime";
import type { CancellableRequest, ResourceDetailSection, ResourceEventSummary, ResourceSummary } from "./types";

type StorageRows = ResourceDetailSection["rows"];

export interface StorageObject {
	apiVersion: string;
	kind: string;
	namespace: string | null;
	name: string;
	/** Set only when the object was read. */
	uid: string | null;
}

/** Only `missing` says that the object does not exist. */
export type StorageReadState = "read" | "denied" | "missing" | "failed" | "truncated";

export interface StorageLink {
	object: StorageObject;
	state: StorageReadState;
}

/** The claim's volumeName checked against the volume's claimRef. */
export type StorageBinding =
	| "unbound"
	| "verified"
	| "mismatch"
	| "reserved"
	| "unclaimed"
	| "volumeMissing"
	| "unverified";

export interface StorageFinding {
	severity: "info" | "warning" | "error";
	title: string;
	detail: string;
	next: StorageObject | null;
}

export interface StorageConsumer {
	object: StorageObject;
	phase: string | null;
	node: string | null;
	volumes: string[];
	ephemeral: boolean;
}

export interface StorageEvent {
	object: StorageObject;
	event: ResourceEventSummary;
}

export interface StorageClaimDiagnosis {
	claim: StorageLink;
	phase: string | null;
	binding: StorageBinding;
	findings: StorageFinding[];
	configured: StorageRows;
	observed: StorageRows;
	unknown: StorageRows;
	volume: StorageLink | null;
	storageClass: StorageLink | null;
	consumers: StorageConsumer[];
	consumersState: StorageReadState;
	events: StorageEvent[];
}

export interface StorageDiagnosis {
	cluster: string;
	subject: StorageObject;
	readAt: string;
	claims: StorageClaimDiagnosis[];
	omittedClaims: number;
}

export async function getStorageDiagnosis(
	client: TauriClient,
	clusterContext: string,
	kind: string,
	name: string,
	namespace: string,
	uid?: string,
	kubeconfigEnvVar?: string,
	cancellable?: CancellableRequest,
): Promise<StorageDiagnosis> {
	return client.invoke<StorageDiagnosis>("get_storage_diagnosis", {
		clusterContext,
		kind,
		name,
		namespace,
		uid,
		...kubeconfigArg(kubeconfigEnvVar),
		...cancellableArg(cancellable),
	});
}

/** The core PersistentVolumeClaims and Pods the diagnosis covers. */
export function hasStorageDiagnosis({ dynamic, apiVersion, kind, namespace }: ResourceSummary): boolean {
	return !dynamic && Boolean(namespace) && (apiVersion ?? "v1") === "v1" &&
		(kind === "PersistentVolumeClaim" || kind === "Pod");
}

export const STORAGE_BINDING_LABELS = {
	unbound: "No volume named",
	verified: "Binding verified",
	mismatch: "Binding mismatch",
	reserved: "Volume reserved",
	unclaimed: "Volume unclaimed",
	volumeMissing: "Volume missing",
	unverified: "Binding not verified",
} satisfies Record<StorageBinding, string>;

export const STORAGE_READ_LABELS = {
	read: "Read",
	denied: "Permission denied",
	missing: "Not found",
	failed: "Could not read",
	truncated: "Partial list",
} satisfies Record<StorageReadState, string>;

export function storageObjectLabel({ kind, name }: StorageObject): string {
	return `${kind}/${name}`;
}
