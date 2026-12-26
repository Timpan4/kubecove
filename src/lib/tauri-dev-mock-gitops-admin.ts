import { stringify } from "yaml";
import type { DeliveryObjectRef } from "./delivery-types";
import type {
	ArgoProjectSettings,
	ArgoAdminInstance,
	ArgoAdminInventory,
	FluxAdminExport,
	FluxAdminExportRequest,
	FluxAdminInventory,
	GitOpsAdminAccess,
	GitOpsAdminChange,
	GitOpsAdminRequest,
	GitOpsAffectedConsumer,
	GitOpsDependents,
	GitOpsFailureGroup,
	GitOpsIndependentFailure,
	GitOpsSharedFailures,
} from "./gitops-admin-types";
import type { GitOpsReadGap } from "./gitops-controllers";
import type { PlanItem, PlanOperation, PlanPreview } from "./plans-types";
import type { MockArgs } from "./tauri-dev-mock-contract";
import { now } from "./tauri-dev-mock-data";
import { registerPlanPreviewMock } from "./tauri-dev-mock-plans";

/** Argo CD and Flux administration (ADR 0054). Texts read as `commands/admin` writes them. */

export const GITOPS_ADMIN_MODES = [
	"base",
	/** One repository and one Flux source fail for several tenants, beside an unrelated failure. */
	"sharedSource",
	/** The shared source answers again. One consumer has not recovered yet. */
	"sourceRestored",
	/** Argo CD may not read one repository. Everything else works. */
	"deniedRepository",
	/** Applications still name a destination that was removed. */
	"removedDestination",
	/** The repo-server and kustomize-controller are down. */
	"controllerOutage",
	/** The same failure as `sharedSource`, seen by a user who may only read Applications in one namespace. */
	"applicationOnly",
	/** The Flux API groups do not answer. */
	"unavailableApi",
	"noFluxOperator",
] as const;
export type GitOpsAdminMode = (typeof GITOPS_ADMIN_MODES)[number];

let mode: GitOpsAdminMode = "base";
let reviews = 0;
export function configureGitOpsAdmin(next: GitOpsAdminMode): void {
	mode = next;
}

const SINCE = "2026-06-29T09:12:00Z";
const REPOSITORY = "git://git-server.e2e-system.svc.cluster.local:9418/fixtures.git";
const IN_CLUSTER = "https://kubernetes.default.svc";
const EDGE = "https://edge.example.test:6443";
const API = {
	Application: "argoproj.io/v1alpha1",
	ApplicationSet: "argoproj.io/v1alpha1",
	AppProject: "argoproj.io/v1alpha1",
	Secret: "v1",
	Deployment: "apps/v1",
	Kustomization: "kustomize.toolkit.fluxcd.io/v1",
	HelmRelease: "helm.toolkit.fluxcd.io/v2",
	GitRepository: "source.toolkit.fluxcd.io/v1",
	HelmRepository: "source.toolkit.fluxcd.io/v1",
	FluxInstance: "fluxcd.controlplane.io/v1",
	ResourceSet: "fluxcd.controlplane.io/v1",
	ResourceSetInputProvider: "fluxcd.controlplane.io/v1",
} as const;

export const gitOpsAdminUid = (kind: string, name: string) => `mock-uid-admin-${kind.toLowerCase()}-${name}`;

function ref(cluster: string, kind: keyof typeof API, namespace: string, name: string): DeliveryObjectRef {
	return { cluster, apiVersion: API[kind], kind, namespace, name, uid: gitOpsAdminUid(kind, name) };
}

const denied = (permission: string, namespace: string | null = null): GitOpsReadGap => ({ permission, namespace, outcome: "denied" });

export function gitOpsSharedFailuresMock(cluster: string): GitOpsSharedFailures {
	const app = (name: string, project: string, message: string | undefined): GitOpsAffectedConsumer => ({
		object: ref(cluster, "Application", "argocd", name), project, state: message ? "failing" : "waiting", ...(message && { message, since: SINCE }),
	});
	const flux = (kind: "Kustomization" | "HelmRelease", name: string, message: string | undefined, via?: DeliveryObjectRef): GitOpsAffectedConsumer => ({
		object: ref(cluster, kind, "flux-system", name), state: message ? "failing" : "waiting", ...(message && { message, since: SINCE }), ...(via && { via }),
	});
	const refused = "Failed to fetch the repository: connection refused.";
	const repository = (message: string, affected: GitOpsAffectedConsumer[]): GitOpsFailureGroup => ({
		id: `argo:repository:${REPOSITORY}`,
		cause: { provider: "argo", kind: "repository", label: REPOSITORY },
		message, since: SINCE, affected,
	});
	const platform = ref(cluster, "GitRepository", "flux-system", "platform");
	const source: GitOpsFailureGroup = {
		id: "flux:source:GitRepository/flux-system/platform",
		cause: { provider: "flux", kind: "source", label: "GitRepository flux-system/platform", object: platform },
		message: "GitRepository flux-system/platform reports: connection refused.",
		since: SINCE,
		affected: [
			flux("Kustomization", "platform", "Source artifact not found."),
			flux("HelmRelease", "metrics-gateway", "Dependency flux-system/platform is not ready.", ref(cluster, "Kustomization", "flux-system", "platform")),
		],
	};
	const ledger: GitOpsIndependentFailure = {
		provider: "argo", object: ref(cluster, "Application", "argocd", "tenant-ledger"), project: "e2e-tenants",
		message: "Health is Degraded.", since: SINCE,
	};
	const answer = (groups: GitOpsFailureGroup[], independent: GitOpsIndependentFailure[], readGaps: GitOpsReadGap[] = []): GitOpsSharedFailures => ({
		cluster, readAt: now, groups, independent, complete: readGaps.length === 0, readGaps,
	});
	switch (mode) {
		case "sharedSource":
			return answer([repository(refused, [app("root-application", "e2e-root", refused), app("tenant-catalog", "e2e-tenants", refused)]), source], [ledger]);
		case "sourceRestored":
			return answer([repository(refused, [app("tenant-catalog", "e2e-tenants", refused)])], [ledger]);
		case "deniedRepository": {
			const text = "Argo CD may not read the repository: authentication required.";
			return answer([repository(text, [app("tenant-catalog", "e2e-tenants", text)])], [ledger]);
		}
		case "removedDestination": {
			const text = `Argo CD has no cluster registered for ${EDGE}.`;
			return answer([{
				id: `argo:destination:${EDGE}`, cause: { provider: "argo", kind: "destination", label: EDGE },
				message: text, since: SINCE, affected: [app("platform-metrics", "e2e-platform", text)],
			}], [ledger]);
		}
		case "controllerOutage":
			return answer([
				{
					id: "argo:controller:argocd/repo-server",
					cause: { provider: "argo", kind: "controller", label: "repo-server in argocd", object: ref(cluster, "Deployment", "argocd", "argocd-repo-server") },
					message: "repo-server in argocd is not ready, so Argo CD cannot render these Applications.", since: SINCE,
					affected: [app("root-application", "e2e-root", undefined), app("tenant-catalog", "e2e-tenants", undefined), app("tenant-ledger", "e2e-tenants", undefined)],
				},
				{
					id: "flux:controller:flux-system/kustomize-controller",
					cause: { provider: "flux", kind: "controller", label: "kustomize-controller in flux-system", object: ref(cluster, "Deployment", "flux-system", "kustomize-controller") },
					message: "kustomize-controller in flux-system is not ready, so Flux does not reconcile these objects.", since: SINCE,
					affected: [flux("Kustomization", "platform", undefined)],
				},
			], [ledger]);
		case "applicationOnly":
			return answer([{
				...repository(refused, [app("tenant-catalog", "e2e-tenants", refused)]),
				hidden: { message: "More consumers may exist in namespaces you may not read." },
			}], [], [denied("list applications.argoproj.io"), denied("list kustomizations.kustomize.toolkit.fluxcd.io")]);
		case "unavailableApi":
			return answer([], [ledger], [{ permission: "list kustomizations.kustomize.toolkit.fluxcd.io", namespace: null, outcome: "failed" }]);
		case "base":
		case "noFluxOperator":
			return answer([], []);
	}
}

const refuse = (requiredPermission: string): GitOpsAdminAccess => ({
	allowed: false, requiredPermission, reason: `Administration needs ${requiredPermission}. Access to Applications does not include it.`,
});

function dependents(cluster: string, names: string[]): GitOpsDependents {
	return { objects: names.map((name) => ref(cluster, name === "shop-generators" ? "ApplicationSet" : "Application", "argocd", name)) };
}

function argoInstance(cluster: string): ArgoAdminInstance {
	const base = { namespace: "argocd", version: "v3.4.1" };
	if (mode === "applicationOnly") return { ...base, access: refuse("list secrets in argocd"), repositories: [], destinations: [], projects: [] };
	const failing = mode === "sharedSource" || mode === "sourceRestored" || mode === "deniedRepository";
	const removed = mode === "removedDestination";
	return {
		...base,
		access: { allowed: true, requiredPermission: "list secrets in argocd" },
		repositories: [
			{
				object: ref(cluster, "Secret", "argocd", "repo-fixtures"), role: "repository", name: "fixtures", url: REPOSITORY, repositoryType: "git",
				connection: failing ? { state: "failing", detail: "An Application that uses it reports a failed read." } : { state: "working", detail: "Applications that use it report a current comparison." },
				dependents: dependents(cluster, ["root-application", "tenant-catalog", "tenant-ledger", "shop-generators"]),
			},
			{
				object: ref(cluster, "Secret", "argocd", "repo-charts"), role: "repository", name: "charts", url: "https://charts.example.test/stable", repositoryType: "helm",
				managedBy: { cluster, apiVersion: "external-secrets.io/v1", kind: "ExternalSecret", namespace: "argocd", name: "repo-charts" },
				connection: { state: "notReported", detail: "No readable Application uses it." },
				dependents: { objects: [] },
			},
		],
		destinations: [
			{ name: "in-cluster", server: IN_CLUSTER, registered: true, connection: { state: "working", detail: "Applications that use it report a current comparison." }, dependents: dependents(cluster, ["root-application", "tenant-catalog", "tenant-ledger"]) },
			{
				...(!removed && { object: ref(cluster, "Secret", "argocd", "cluster-edge") }),
				name: removed ? EDGE : "edge", server: EDGE, registered: !removed,
				connection: removed ? { state: "failing", detail: "Applications use it, and no Secret registers it." } : { state: "working", detail: "Applications that use it report a current comparison." },
				dependents: dependents(cluster, ["platform-metrics"]),
			},
		],
		projects: [
			{
				object: ref(cluster, "AppProject", "argocd", "e2e-tenants"), resourceVersion: "41", description: "Tenant applications",
				sourceRepos: [REPOSITORY], destinations: [{ server: IN_CLUSTER, namespace: "tenant-*" }],
				roles: [{ name: "deployer", description: "Syncs tenant applications", policies: ["p, proj:e2e-tenants:deployer, applications, sync, e2e-tenants/*, allow"], groups: ["tenant-operators"], tokens: 1 }],
				orphans: { enabled: true, warns: true, ignored: 1, reporting: 1 },
				dependents: dependents(cluster, ["tenant-catalog", "tenant-ledger"]),
			},
		],
		signIn: { state: "configured", types: ["Dex: github"], adminEnabled: false, defaultRole: "role:readonly" },
		notifications: { state: "configured", services: ["slack"], triggers: ["on-sync-failed"], templates: 2 },
	};
}

export function argoAdminInventoryMock(cluster: string): ArgoAdminInventory {
	return {
		cluster, readAt: now, state: mode === "controllerOutage" ? "degraded" : "ready", instances: [argoInstance(cluster)],
		readGaps: [],
	};
}

export function fluxAdminInventoryMock(cluster: string): FluxAdminInventory {
	const permission = "list deployments.apps in flux-system and list kustomizations.kustomize.toolkit.fluxcd.io in all namespaces";
	const empty: FluxAdminInventory = {
		cluster, readAt: now, state: "ready", access: { allowed: true, requiredPermission: permission },
		controllers: [], missingKinds: [], unknownKinds: [], latency: [], sourceFailures: [], tenants: [], crossNamespace: [], impersonation: [], readGaps: [],
	};
	if (mode === "applicationOnly") return { ...empty, state: "unreadable", access: { ...refuse("list deployments.apps in flux-system"), requiredPermission: permission } };
	const platform = ref(cluster, "Kustomization", "flux-system", "platform");
	const gateway = ref(cluster, "HelmRelease", "flux-system", "metrics-gateway");
	const tenant = ref(cluster, "Kustomization", "tenant-catalog", "catalog");
	const source = ref(cluster, "GitRepository", "flux-system", "platform");
	const controllers = [["source-controller", "v1.8.0"], ["kustomize-controller", "v1.8.0"], ["helm-controller", mode === "unavailableApi" ? undefined : "v1.5.0"]] as const;
	const running = controllers.map(([component, version]) => ({ component, namespace: "flux-system", ...(version && { version }), crossNamespaceRefsBlocked: false }));
	if (mode === "unavailableApi") {
		return {
			...empty, state: "incomplete", controllers: running, unknownKinds: ["Kustomization", "HelmRelease", "GitRepository"],
			readGaps: [{ permission: "list kustomizations.kustomize.toolkit.fluxcd.io", namespace: null, outcome: "failed" }],
		};
	}
	return {
		...empty,
		state: mode === "controllerOutage" ? "degraded" : "ready",
		controllers: running,
		missingKinds: ["ImageRepository"],
		latency: [{ object: platform, interval: "5m", lastReconciledAt: SINCE, duration: "42s", overdue: mode === "controllerOutage" }],
		sourceFailures: mode === "sharedSource" ? [{ object: source, message: "connection refused", since: SINCE, dependents: { objects: [platform, gateway] } }] : [],
		tenants: [
			{ namespace: "tenant-catalog", objects: 1, identity: "ownAccounts", detail: "1 object applies as service account deployer in namespace tenant-catalog. Its permissions were not checked." },
			{ namespace: "flux-system", objects: mode === "noFluxOperator" ? 2 : 3, identity: "controller", detail: "2 objects apply with the permissions of the controller." },
			{ namespace: "tenant-ledger", objects: 1, identity: "notKnown", detail: "Not known, because not every HelmRelease here could be read." },
		],
		crossNamespace: [{ object: tenant, target: source, field: "spec.sourceRef", blocked: false }],
		impersonation: [{ namespace: "tenant-catalog", serviceAccount: "deployer", exists: true, defaulted: false, objects: [tenant] }],
		...(mode !== "noFluxOperator" && { operator: {
			instances: [{ object: ref(cluster, "FluxInstance", "flux-system", "flux"), requestedVersion: "2.8.x", appliedRevision: "v2.8.0", components: controllers.map(([component]) => component), sync: "https://git.example.test/platform/fleet.git", ready: true, message: "Reconciliation finished." }],
			resourceSets: [{ object: ref(cluster, "ResourceSet", "flux-system", "tenants"), inputProviders: [ref(cluster, "ResourceSetInputProvider", "flux-system", "tenant-list")], inlineInputs: 1, generated: [tenant], ready: true }],
		} }),
	};
}

const OPERATIONS = {
	registerRepository: ["create", "Secret", ({ shown }) => `Registers ${shown} in Argo CD.`],
	registerDestination: ["create", "Secret", ({ shown }) => `Registers ${shown} as a destination of Argo CD.`],
	createProject: ["create", "AppProject", ({ shown }) => `Creates Argo CD project ${shown}. It has no roles yet.`],
	editProject: ["edit", "AppProject", ({ shown }) => `Changes what Applications in project ${shown} may use. Roles, sync windows and signature keys stay.`],
	rotateRepositoryCredential: ["edit", "Secret", ({ shown }) => `Replaces the credential that Argo CD uses for repository ${shown}. Its address and other settings stay.`],
	rotateDestinationCredential: ["edit", "Secret", ({ shown }) => `Replaces the credential that Argo CD uses for cluster ${shown}. Its address and other settings stay.`],
	removeRepository: ["delete", "Secret", ({ shown }) => `Argo CD forgets repository ${shown} and its credential. The repository itself does not change.`],
	removeDestination: ["delete", "Secret", ({ shown }) => `Argo CD forgets cluster ${shown} and its credential, and stops managing what it deployed there.`],
	removeProject: ["delete", "AppProject", ({ shown }) => `Removes project ${shown} with its roles. Argo CD stops syncing Applications that name it.`],
} satisfies Record<GitOpsAdminChange["action"], [PlanOperation, "Secret" | "AppProject", (change: { shown: string }) => string]>;

/** Its cluster generator selects every destination. */
const CLUSTER_SET = "ApplicationSet argocd/platform";

/** What an effect calls the object: its address, or its name. */
function shownName(change: GitOpsAdminChange, known: ArgoAdminInstance["repositories" | "destinations" | "projects"][number] | undefined): string {
	if (change.action === "registerRepository") return `repository ${change.name} at ${change.url}`;
	if (change.action === "registerDestination") return `cluster ${change.name} at ${change.server}`;
	if (change.action === "createProject") return change.name;
	return known && "name" in known && known.name ? known.name : change.target.name;
}

function projectYaml(namespace: string, name: string, { description, sourceRepos, destinations, orphanWarnings }: ArgoProjectSettings): string {
	return stringify({
		apiVersion: API.AppProject, kind: "AppProject", metadata: { name, namespace },
		spec: { ...(description && { description }), destinations, ...(orphanWarnings !== undefined && { orphanedResources: { warn: orphanWarnings } }), sourceRepos },
	});
}

export function gitOpsAdministrationPreviewMock({ clusterContext, namespace, change }: GitOpsAdminRequest): PlanPreview {
	const instance = argoInstance(clusterContext);
	if (!instance.access.allowed) throw { kind: "forbidden", message: instance.access.reason };
	const [operation, kind, effect] = OPERATIONS[change.action];
	const target = "target" in change ? change.target : undefined;
	const name = change.action === "registerRepository" ? `repo-${change.name}` : change.action === "registerDestination" ? `cluster-${change.name}` : "name" in change ? change.name : change.target.name;
	const known = [...instance.repositories, ...instance.destinations, ...instance.projects].find((item) => item.object?.uid === target?.uid && item.object?.name === target?.name);
	if (target && !known) throw { kind: "validation", message: `${kind} ${namespace}/${name} changed since it was selected. Refresh the administration page.` };
	if (change.action === "editProject" && !(known && "resourceVersion" in known && known.resourceVersion === change.resourceVersion)) {
		throw { kind: "validation", message: `Project ${name} changed after you opened it. Refresh the administration page and edit it again.` };
	}
	const owner = known && "managedBy" in known ? known.managedBy : undefined;
	const blocked = owner && `${owner.kind} ${owner.name} manages this object and would undo the change. Change it there.`;
	const credential = "credential" in change ? change.credential : undefined;
	const live = instance.projects.find((item) => item === known);
	const liveSettings = live && { ...live, ...(live.orphans.enabled && { orphanWarnings: live.orphans.warns }) };
	const uses = !blocked && (operation === "delete" || change.action.startsWith("rotate")) ? known?.dependents : undefined;
	const item: PlanItem = {
		id: "1", operation, target: { apiVersion: API[kind], kind, namespace, name }, review: blocked ? "blocked" : "ready", ...(blocked && { reason: blocked }), effect: effect({ shown: shownName(change, known) }),
		...(target && { uid: target.uid, resourceVersion: "41" }),
		...(kind === "Secret" && !blocked && { partialReason: "Secret values are not shown." }),
		...(liveSettings && { beforeYaml: projectYaml(namespace, name, liveSettings) }),
		...("settings" in change && { afterYaml: projectYaml(namespace, name, change.settings) }),
		...(owner && { managedBy: { apiVersion: owner.apiVersion ?? "", kind: owner.kind, namespace, name: owner.name } }),
		notices: [
			...(credential ? [`The credential comes from Secret ${credential.name}. KubeCove reads it when you confirm and does not keep it.`, "The dry run did not include the credential, so the confirmed write can still be refused."] : []),
			...(change.action === "registerDestination" ? [`${CLUSTER_SET} can generate Applications for this cluster and deploy to it. KubeCove cannot preview them.`] : []),
			...(change.action === "removeDestination" && !blocked ? [`${CLUSTER_SET} stops generating Applications for this cluster. It can delete them and what they deployed. KubeCove cannot preview that.`] : []),
			...(change.action === "registerRepository" && !credential ? ["Argo CD reads this repository without a credential."] : []),
			...(uses?.objects ?? []).map((object) => `Used by ${object.kind} ${object.namespace}/${object.name}.`),
			...(uses && (change.action === "removeDestination" || change.action === "rotateDestinationCredential") ? [`Used by ${CLUSTER_SET}.`] : []),
			...(uses && !uses.objects.length ? ["No Application or ApplicationSet uses it."] : []),
		],
	};
	return {
		...(blocked ? { blockedReason: blocked } : { reviewId: `mock-gitops-admin-review-${++reviews}` }), kind: "gitOpsAdministration", clusterContext, inputDigest: `mock-digest-${change.action}`,
		onFailure: "stop", items: [item], notices: [],
	};
}

export function fluxAdminExportMock({ purpose, version }: FluxAdminExportRequest): FluxAdminExport {
	if (mode === "applicationOnly") throw { kind: "forbidden", message: refuse("list deployments.apps in flux-system").reason };
	if (purpose === "upgrade" && !version) throw { kind: "validation", message: "An upgrade needs the Flux version to move to." };
	if (mode === "noFluxOperator" && purpose === "upgrade") {
		return {
			purpose, repository: "https://git.example.test/platform/fleet.git", files: [],
			steps: [`Run flux install --version=v${version} --export and replace gotk-components.yaml with its output.`, "Commit the file to the owning repository and open a review there."],
			notices: ["KubeCove does not apply or push this change."],
		};
	}
	return {
		purpose, repository: "https://git.example.test/platform/fleet.git",
		files: [{ path: "clusters/production/flux-system/flux-instance.yaml", content: `apiVersion: fluxcd.controlplane.io/v1\nkind: FluxInstance\nmetadata:\n  name: flux\n  namespace: flux-system\nspec:\n  distribution:\n    version: "${version ?? "2.8.x"}"\n    registry: ghcr.io/fluxcd\n` }],
		steps: ["Commit the file to the owning repository.", "Open a review there. Flux applies it after the merge."],
		notices: ["KubeCove does not apply or push this change."],
	};
}

type AdminArgs = MockArgs & { request?: object };
const cluster = (args: AdminArgs) => args.clusterContext ?? "mock-dev";

export const gitopsAdminHandlers = {
	get_gitops_shared_failures: (args: AdminArgs) => gitOpsSharedFailuresMock(cluster(args)),
	get_argo_admin_inventory: (args: AdminArgs) => argoAdminInventoryMock(cluster(args)),
	get_flux_admin_inventory: (args: AdminArgs) => fluxAdminInventoryMock(cluster(args)),
	// SAFETY: only the typed preview wrapper invokes this command.
	preview_gitops_administration: (args: AdminArgs) => registerPlanPreviewMock(gitOpsAdministrationPreviewMock(args.request as GitOpsAdminRequest)),
	// SAFETY: only the typed export wrapper invokes this command.
	export_flux_administration: (args: AdminArgs) => fluxAdminExportMock(args.request as FluxAdminExportRequest),
};
