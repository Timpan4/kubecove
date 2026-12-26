import type { ProfileCompatibility, ProfileSummary } from "./profile-types";
import type { MockHandler } from "./tauri-dev-mock-contract";
import { now } from "./tauri-dev-mock-data";

// The profile catalog and its compatibility checks. Texts read as `commands/profiles/compatibility.rs`
// writes them. The third profile exists only here: neither client knows any of the kinds.

export const profileCatalog: ProfileSummary[] = [
	{ id: "keda-scaledobject", title: "KEDA ScaledObject", apiVersions: ["keda.sh/v1alpha1"], kind: "ScaledObject" },
	{ id: "cert-manager-certificate", title: "cert-manager Certificate", apiVersions: ["cert-manager.io/v1"], kind: "Certificate" },
	{ id: "example-queue", title: "Example Queue", apiVersions: ["queues.example.test/v1"], kind: "Queue" },
];

const groupOf = (apiVersion: string) => apiVersion.split("/")[0];

/** The profile that covers a kind, at whatever version. */
export const profileOf = (apiVersion: string, kind: string) => profileCatalog.find((profile) =>
	profile.kind === kind && groupOf(profile.apiVersions[0]) === groupOf(apiVersion));

let removedCrd: string | null = null;

/** Scenarios remove the CRD of the profile with this id, or restore it with null. */
export function configureProfiles(removed: string | null): void {
	removedCrd = removed;
}

export const isCrdRemoved = (id: string): boolean => id === removedCrd;

type Read = ProfileCompatibility["reads"][number];
type Check = Pick<ProfileCompatibility, "support" | "summary" | "servedVersions"> & { reads?: Read[] };

const allowed = (label: string, ...permissions: string[]): Read[] => permissions.map((permission) => ({ label, permission, state: "allowed" }));

function checkOf(id: string, namespaces: string[]): Check | undefined {
	const denied = (label: string, permission: string): Read => ({ label, permission, state: "denied", message: namespaces.length ? `no permission in ${namespaces.join(", ")}` : "no cluster-wide permission" });
	const partial = { support: "partial", summary: "Works, but the parts below that you cannot read show as gaps." } as const;
	const checks = new Map<string, Check>([
		["keda-scaledobject", {
			...partial,
			servedVersions: ["keda.sh/v1alpha1"],
			reads: [
				...allowed("ScaledObject", "get scaledobjects.keda.sh"),
				...allowed("Links from workloads", "list scaledobjects.keda.sh"),
				...allowed("Scale target", "get deployments.apps", "get statefulsets.apps"),
				{ label: "Scale target", permission: "get rollouts.argoproj.io", state: "notServed", message: "this cluster does not serve argoproj.io/v1alpha1 Rollout" },
				...allowed("Created HPA", "get horizontalpodautoscalers.autoscaling"),
				denied("Trigger authentication", "get triggerauthentications.keda.sh"),
				...allowed("Trigger authentication", "get clustertriggerauthentications.keda.sh"),
			],
		}],
		["cert-manager-certificate", {
			...partial,
			servedVersions: ["cert-manager.io/v1"],
			reads: [
				...allowed("Certificate", "get certificates.cert-manager.io"),
				...allowed("Links from workloads", "list certificates.cert-manager.io"),
				...allowed("Issuer", "get issuers.cert-manager.io", "get clusterissuers.cert-manager.io"),
				denied("Secret", "get secrets"),
				...allowed("Latest request", "list certificaterequests.cert-manager.io"),
			],
		}],
		["example-queue", {
			support: "versionMismatch",
			summary: "Shows the generic view: this profile covers queues.example.test/v1, and the cluster serves queues.example.test/v2.",
			servedVersions: ["queues.example.test/v2"],
		}],
	]);
	return checks.get(id);
}

export function profileCheck(cluster: string, id: string, namespaces: string[]): ProfileCompatibility {
	const profile = profileCatalog.find((own) => own.id === id);
	const check = checkOf(id, namespaces);
	if (!profile || !check) throw new Error(`Unknown resource profile ${id}`);
	const removed: Check = {
		support: "notServed",
		summary: `This cluster has no ${groupOf(profile.apiVersions[0])} ${profile.kind} CRD, so there is nothing to show.`,
		servedVersions: [],
	};
	return { id, cluster, checkedAt: now, reads: [], notes: [], ...(isCrdRemoved(id) ? removed : check) };
}

export const resourceProfilesHandlers = {
	list_resource_profiles: () => profileCatalog,
	preview_resource_profile: ({ clusterContext = "mock-dev", profileId = "", namespaces = [] }) => profileCheck(clusterContext, profileId, namespaces),
} satisfies Record<string, MockHandler>;
