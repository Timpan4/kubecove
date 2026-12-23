import type { MockArgs } from "./tauri-dev-mock-contract";
import { now } from "./tauri-dev-mock-data";
import type { StorageClaimDiagnosis, StorageDiagnosis, StorageObject } from "./storage-diagnosis";
import type { ResourceSummary } from "./types";

const object = (kind: string, name: string, namespace: string | null = null): StorageObject => ({
	apiVersion: kind === "StorageClass" ? "storage.k8s.io/v1" : "v1", kind, namespace, name, uid: null,
});
const row = (label: string, value: string) => ({ label, value });
const claimSpec = (size: string, storageClass: string, volume: string) => [
	row("Requested", size),
	row("Access modes", "ReadWriteOnce"),
	row("Volume mode", "Filesystem"),
	row("StorageClass", storageClass),
	row("Volume name", volume),
];
const bound = (size: string) => [row("Phase", "Bound"), row("Actual capacity", size), row("Actual access modes", "ReadWriteOnce")];
const localClass = (provisioner: string) => [
	row("Provisioner", provisioner),
	row("Binding mode", "WaitForFirstConsumer"),
	row("Class reclaim policy", "Delete"),
	row("Volume expansion", "Not allowed"),
];

const gatewayPod = object("Pod", "metrics-gateway-9f6d4f7c9-7j2p4", "platform");

// One claim per state the clients present. Every string is what the Rust diagnosis writes.
const claims = new Map<string, StorageClaimDiagnosis>([
	["platform/metrics-gateway-cache", {
		claim: { object: object("PersistentVolumeClaim", "metrics-gateway-cache", "platform"), state: "read" },
		phase: "Bound",
		binding: "verified",
		findings: [],
		configured: [
			...claimSpec("5Gi", "local-path", "pv-metrics-gateway-cache"),
			...localClass("rancher.io/local-path"),
			row("Volume claimRef", "platform/metrics-gateway-cache · UID 6f1c2f0e-metrics-cache"),
			row("Volume reclaim policy", "Delete"),
			row("Volume capacity", "5Gi"),
		],
		observed: [...bound("5Gi"), row("Volume phase", "Bound")],
		unknown: [],
		volume: { object: object("PersistentVolume", "pv-metrics-gateway-cache"), state: "read" },
		storageClass: { object: object("StorageClass", "local-path"), state: "read" },
		consumers: [{ object: gatewayPod, phase: "Running", node: "worker-a", volumes: ["cache"], ephemeral: false }],
		consumersState: "read",
		events: [],
	}],
	["payments-production-eu-west-2/checkout-media-cache", {
		claim: { object: object("PersistentVolumeClaim", "checkout-media-cache", "payments-production-eu-west-2"), state: "read" },
		phase: "Bound",
		binding: "unverified",
		findings: [],
		configured: claimSpec("20Gi", "premium-rwo", "pvc-checkout-media"),
		observed: bound("20Gi"),
		unknown: [
			row("PersistentVolume pvc-checkout-media", "Permission denied to get persistentvolumes."),
			row("StorageClass premium-rwo", "Permission denied to get storageclasses."),
		],
		volume: { object: object("PersistentVolume", "pvc-checkout-media"), state: "denied" },
		storageClass: { object: object("StorageClass", "premium-rwo"), state: "denied" },
		consumers: [],
		consumersState: "read",
		events: [],
	}],
	["tenant-ledger/data-ledger-0", {
		claim: { object: object("PersistentVolumeClaim", "data-ledger-0", "tenant-ledger"), state: "read" },
		phase: "Bound",
		binding: "mismatch",
		findings: [
			{
				severity: "error",
				title: "The volume belongs to another claim",
				detail: "PersistentVolume pv-data-ledger-0 has claimRef tenant-ledger/data-ledger-0 · UID 0a91-previous-claim. This claim has UID 7c20-current-claim, so they are not bound to each other.",
				next: object("PersistentVolume", "pv-data-ledger-0"),
			},
		],
		configured: [
			...claimSpec("50Gi", "local-path", "pv-data-ledger-0"),
			...localClass("rancher.io/local-path"),
			row("Volume claimRef", "tenant-ledger/data-ledger-0 · UID 0a91-previous-claim"),
			row("Volume reclaim policy", "Retain"),
			row("Volume capacity", "50Gi"),
		],
		observed: [...bound("50Gi"), row("Volume phase", "Released")],
		unknown: [],
		volume: { object: object("PersistentVolume", "pv-data-ledger-0"), state: "read" },
		storageClass: { object: object("StorageClass", "local-path"), state: "read" },
		consumers: [],
		consumersState: "read",
		events: [],
	}],
	["default/registry-data", {
		claim: { object: object("PersistentVolumeClaim", "registry-data", "default"), state: "read" },
		phase: "Pending",
		binding: "unbound",
		findings: [
			{
				severity: "info",
				title: "Waiting for a first consumer",
				detail: "StorageClass hostpath binds only when a Pod uses the claim. No running or pending Pod does.",
				next: object("StorageClass", "hostpath"),
			},
		],
		configured: [...claimSpec("10Gi", "hostpath", "Not set"), ...localClass("docker.io/hostpath")],
		observed: [row("Phase", "Pending"), row("Actual capacity", "Not reported"), row("Actual access modes", "Not reported")],
		unknown: [],
		volume: null,
		storageClass: { object: object("StorageClass", "hostpath"), state: "read" },
		consumers: [],
		consumersState: "read",
		events: [
			{
				object: object("PersistentVolumeClaim", "registry-data", "default"),
				event: {
					namespace: "default", eventType: "Normal", reason: "WaitForFirstConsumer",
					message: "waiting for first consumer to be created before binding",
					count: 12, lastSeen: "1m", lastSeenAt: "2026-06-29T09:59:00Z", source: "persistentvolume-controller",
				},
			},
		],
	}],
]);

const claimsOf = (kind: string | undefined, namespace: string, name: string | undefined) =>
	kind === "PersistentVolumeClaim"
		? [claims.get(`${namespace}/${name}`)].filter((claim) => claim !== undefined)
		: [...claims.values()].filter((claim) => claim.consumers.some((pod) => pod.object.name === name && pod.object.namespace === namespace));

export function mockStorageDiagnosis(args: MockArgs, rows: ResourceSummary[]): StorageDiagnosis {
	const { clusterContext = "mock-dev", kind = "", name = "" } = args;
	const namespace = args.namespace ?? "";
	const found = claimsOf(kind, namespace, name);
	if (!rows.some((item) => item.name === name) || (kind !== "Pod" && found.length === 0)) {
		throw { kind: "notFound", message: `No fixture storage diagnosis for ${kind} ${namespace}/${name}` };
	}
	return { cluster: clusterContext, subject: object(kind, name, namespace), readAt: now, claims: found, omittedClaims: 0 };
}
