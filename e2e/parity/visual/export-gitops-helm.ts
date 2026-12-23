// Exports the browser-mock responses the GitOps and Helm pages read: Argo CD
// ApplicationSets and AppProjects, each Application's resource details and its
// Kubernetes-transport inspector snapshot, and Helm releases with their details
// and reconciliation. Shapes follow the Rust models the GPUI fixture loads.
import type { FluxAutomationTrace } from "../../../src/lib/flux-automation-types";
import type { TauriClient } from "../../../src/lib/tauri";
import { configureArgoInventory } from "../../../src/lib/tauri-dev-mock-argo";
import { DELIVERY_LIST_MODES, configureDeliveryList } from "../../../src/lib/tauri-dev-mock-delivery-list";
import { GITOPS_CONTROLLER_MODES, configureGitOpsControllers } from "../../../src/lib/tauri-dev-mock-gitops-controllers";
import type { GitOpsControllerHealth } from "../../../src/lib/gitops-controllers";
import type {
	AppError,
	ArgoApplicationSetSummary,
	ArgoApplicationSummary,
	ArgoAppProjectSummary,
	FluxDetectionSummary,
	FluxResourceSummary,
	HealthAssessment,
	HelmReleaseDetails,
	HelmReleaseList,
	HelmReleaseReconciliation,
	ResourceDetailsFull,
	ResourceSummary,
	VersionedList,
} from "../../../src/lib/types";

// The mocks omit the assessment the Rust ApplicationSet and AppProject models
// require; the web counts a missing assessment as unknown.
const UNKNOWN: HealthAssessment = { state: "unknown", completeness: "complete", winningSources: [], reasons: [], evidence: [] };

function withAssessment<T extends { healthAssessment?: HealthAssessment }>(item: T): T & { healthAssessment: HealthAssessment } {
	return { ...item, healthAssessment: item.healthAssessment ?? UNKNOWN };
}

// Browser mocks omit owner fields the Rust model requires, as in `export-fixture.ts`.
function withRustOwnerFields(row: ResourceSummary): ResourceSummary {
	const owner = row.gitOpsOwner;
	return owner ? { ...row, gitOpsOwner: { provenance: "browser-mock", ...owner, partial: owner.partial ?? owner.confidence !== "inventory" } } : row;
}

/** The kind `gitOpsSelectionResource` gives an Application row, which the Details button inspects. */
const APPLICATION_KIND = { kind: "Application", apiVersion: "argoproj.io/v1alpha1", group: "argoproj.io", version: "v1alpha1", plural: "applications", namespaced: true };

export async function exportGitOpsPage(client: TauriClient, clusterContext: string | undefined, argoDetected: boolean) {
	if (!argoDetected) return { appSets: [], projects: [], applications: [], manyArgo: [], manyApplications: [], sameNameArgo: [], sameNameApplications: [] };
	// The fixture keeps rows only; its reads report the mock list version themselves.
	const appSets = (await client.invoke<VersionedList<ArgoApplicationSetSummary>>("list_argocd_appsets", { clusterContext })).items.map(withAssessment);
	const projects = (await client.invoke<VersionedList<ArgoAppProjectSummary>>("list_argocd_appprojects", { clusterContext })).items.map(withAssessment);
	const base = await exportApplications(client, clusterContext);
	try {
		configureArgoInventory("many");
		const many = await exportApplications(client, clusterContext);
		configureArgoInventory("same-name");
		const sameName = await exportApplications(client, clusterContext);
		return { appSets, projects, applications: base.applications, manyArgo: many.apps, manyApplications: many.applications, sameNameArgo: sameName.apps, sameNameApplications: sameName.applications };
	} finally {
		configureArgoInventory("base");
	}
}

/** The controller health read of each mode `configureGitOpsControllers` sets. */
export async function exportGitOpsControllers(client: TauriClient, clusterContext: string | undefined) {
	const modes: Record<string, GitOpsControllerHealth> = {};
	for (const mode of GITOPS_CONTROLLER_MODES) {
		configureGitOpsControllers(mode);
		modes[mode] = await client.invoke<GitOpsControllerHealth>("get_gitops_controller_health", { clusterContext, namespaces: [] });
	}
	configureGitOpsControllers("healthy");
	return modes;
}

/** Each Flux image and notification row with the details and the trace its Details button reads. */
export async function exportFluxAutomation(client: TauriClient, clusterContext: string | undefined, rows: FluxResourceSummary[]) {
	const exported = [];
	for (const row of rows) {
		const { apiVersion, group, kind } = row.resourceKind;
		if (!["image.toolkit.fluxcd.io", "notification.toolkit.fluxcd.io"].includes(group)) continue;
		const details = await client.invoke<ResourceDetailsFull>("get_dynamic_resource_details", { clusterContext, resourceKind: row.resourceKind, name: row.name, namespace: row.namespace });
		const target = { apiVersion, kind, namespace: row.namespace, name: row.name };
		exported.push({ details: { ...details, summary: withRustOwnerFields(details.summary) }, trace: await client.invoke<FluxAutomationTrace>("get_flux_automation_trace", { clusterContext, target }) });
	}
	return exported;
}

interface DeliveryListReads {
	argoDetected: boolean;
	applications: { Ok: VersionedList<ArgoApplicationSummary> } | { Err: AppError };
	fluxDetected: boolean;
	flux: FluxResourceSummary[];
}

/** The delivery list reads of each context besides the primary one, for each mock mode. */
export async function exportDeliveryLists(client: TauriClient, contexts: string[]) {
	const settled = async <T>(read: Promise<T>) => read.then((value) => ({ Ok: value }), (error) => ({ Err: error }));
	const modes: Record<string, Record<string, DeliveryListReads>> = {};
	const details: ResourceDetailsFull[] = [];
	for (const mode of DELIVERY_LIST_MODES) {
		configureDeliveryList(mode);
		const lists: Record<string, DeliveryListReads> = {};
		for (const clusterContext of contexts) {
			const flux = await client.invoke<FluxDetectionSummary>("detect_flux", { clusterContext });
			const applications = await settled(client.invoke<VersionedList<ArgoApplicationSummary>>("list_argocd_applications", { clusterContext }));
			if (mode === "base" && "Ok" in applications) {
				for (const { name, namespace } of applications.Ok.items) {
					const read = await client.invoke<ResourceDetailsFull>("get_dynamic_resource_details", { clusterContext, resourceKind: APPLICATION_KIND, name, namespace });
					details.push({ ...read, summary: withRustOwnerFields(read.summary) });
				}
			}
			const fluxRows = (await Promise.all(flux.kinds.map((resourceKind) => client.invoke<VersionedList<FluxResourceSummary>>("list_flux_resources", { clusterContext, resourceKind })))).flatMap((list) => list.items);
			for (const { resourceKind, name, namespace } of mode === "base" ? fluxRows : []) {
				const read = await client.invoke<ResourceDetailsFull>("get_dynamic_resource_details", { clusterContext, resourceKind, name, namespace });
				details.push({ ...read, summary: withRustOwnerFields(read.summary) });
			}
			lists[clusterContext] = {
				argoDetected: await client.invoke<boolean>("detect_argocd", { clusterContext }),
				applications,
				fluxDetected: flux.detected,
				flux: fluxRows,
			};
		}
		modes[mode] = lists;
	}
	configureDeliveryList("base");
	return { modes, details };
}

async function exportApplications(client: TauriClient, clusterContext: string | undefined) {
	const apps = (await client.invoke<VersionedList<ArgoApplicationSummary>>("list_argocd_applications", { clusterContext })).items;
	const applications = [];
	for (const app of apps) {
		const details = await client.invoke<ResourceDetailsFull>("get_dynamic_resource_details", { clusterContext, resourceKind: APPLICATION_KIND, name: app.name, namespace: app.namespace });
		const application = { name: app.name, namespace: app.namespace ?? null, project: app.project ?? null, resourceVersion: null, uid: null, apiVersion: APPLICATION_KIND.apiVersion, context: clusterContext, workspaceId: null };
		const inspector = await client.invoke("get_argo_application_inspector", { clusterContext, transport: "kubernetes", application });
		applications.push({ details: { ...details, summary: withRustOwnerFields(details.summary) }, inspector });
	}
	return { apps, applications };
}

/**
 * `list` is the primary context's list. `lists` holds every context's list, so
 * a release opened from another workspace context reads its own context.
 */
export async function exportHelm(client: TauriClient, clusterContext: string | undefined, contexts: string[]) {
	const lists: Record<string, HelmReleaseList> = {};
	const details: HelmReleaseDetails[] = [];
	const reconciliations: HelmReleaseReconciliation[] = [];
	const exported = new Set<string>();
	for (const context of contexts) {
		const list = await client.invoke<HelmReleaseList>("list_helm_releases", { clusterContext: context });
		lists[context] = list;
		for (const release of list.releases) {
			const target = { clusterContext: release.cluster, namespace: release.namespace, storageKind: release.storageKind, storageName: release.storageName };
			const key = JSON.stringify(target);
			if (exported.has(key)) continue;
			exported.add(key);
			details.push(await client.invoke<HelmReleaseDetails>("get_helm_release_details", target));
			const reconciliation = await client.invoke<HelmReleaseReconciliation>("get_helm_release_reconciliation", target);
			reconciliations.push({ ...reconciliation, resources: reconciliation.resources.map((resource) => (resource.liveResource ? { ...resource, liveResource: withRustOwnerFields(resource.liveResource) } : resource)) });
		}
	}
	const list = clusterContext === undefined ? undefined : lists[clusterContext];
	if (!list) throw new Error(`No Helm releases exported for ${clusterContext}`);
	return { list, lists, details, reconciliations };
}
