import { argoAdminInventoryMock, configureGitOpsAdmin, fluxAdminExportMock, fluxAdminInventoryMock, GITOPS_ADMIN_MODES, gitOpsAdministrationPreviewMock, gitOpsSharedFailuresMock } from "../../../src/lib/tauri-dev-mock-gitops-admin";
import { planRunFramesMock } from "../../../src/lib/tauri-dev-mock-plans";
import type { GitOpsAdminChange, GitOpsCredentialReference } from "../../../src/lib/gitops-admin-types";

/** Fixture for the GPUI driver. Argo CD and Flux administration (ADR 0054). Reads are per mock mode. */
export function exportGitopsAdmin(clusterContext: string) {
	const modes = Object.fromEntries(GITOPS_ADMIN_MODES.map((mode) => {
		configureGitOpsAdmin(mode);
		return [mode, { failures: gitOpsSharedFailuresMock(clusterContext), argo: argoAdminInventoryMock(clusterContext), flux: fluxAdminInventoryMock(clusterContext) }];
	}));
	configureGitOpsAdmin("noFluxOperator");
	const upgradeSteps = fluxAdminExportMock({ clusterContext, purpose: "upgrade", version: "2.8.1" });
	configureGitOpsAdmin("base");
	const [instance] = argoAdminInventoryMock(clusterContext).instances;
	const targets = (action: "removeRepository" | "removeDestination" | "removeProject", items: { object?: { name: string; uid?: string } }[]): GitOpsAdminChange[] =>
		items.flatMap(({ object }) => (object?.uid ? [{ action, target: { name: object.name, uid: object.uid } }] : []));
	const credential: GitOpsCredentialReference = { source: "secret", name: "repo-fixtures-next", uid: "mock-uid-repo-fixtures-next" };
	const [repository] = instance.repositories;
	const [project] = instance.projects;
	if (!repository?.object?.uid || !project?.object.uid) throw new Error("The scenarios need a repository and a project.");
	const { description, sourceRepos, destinations } = project;
	const changes: GitOpsAdminChange[] = [
		// The input of `scenarios/gitops-admin.json`.
		{ action: "registerRepository", name: "shared-charts", url: "https://charts.example.test/shared", repositoryType: "helm", credential },
		{ action: "rotateRepositoryCredential", target: { name: repository.object.name, uid: repository.object.uid }, credential },
		{ action: "editProject", target: { name: project.object.name, uid: project.object.uid }, resourceVersion: project.resourceVersion, settings: { description, sourceRepos, destinations: [...destinations, { name: "edge", namespace: "tenant-edge" }], orphanWarnings: true } },
		...targets("removeRepository", instance.repositories),
		...targets("removeDestination", instance.destinations),
		...targets("removeProject", instance.projects),
	];
	return {
		/** What an upgrade answers in the mode `noFluxOperator`: steps and no file. */
		upgradeSteps,
		modes,
		/** Looked up by `change`. `start_plan` answers the first frame and each `get_plan_run` the next one. */
		previews: changes.map((change) => {
			const preview = gitOpsAdministrationPreviewMock({ clusterContext, namespace: instance.namespace, change });
			return { change, preview, frames: planRunFramesMock(preview) };
		}),
		exports: (["bootstrap", "upgrade", "recovery"] as const).map((purpose) => fluxAdminExportMock({ clusterContext, purpose, version: "2.8.1" })),
	};
}
