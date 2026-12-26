import {
	GITOPS_DEFINITION_STATES,
	GITOPS_DEFINITION_SUBJECTS,
	gitopsDefinitionPreviewMock,
	gitopsDefinitionReviewMock,
	gitopsDefinitionRunMock,
	gitopsDefinitionStartChanged,
	gitopsDefinitionStateMock,
	gitopsDefinitionTemplates,
} from "../../../src/lib/tauri-dev-mock-gitops-definitions";

const OBJECTS = [
	["argoproj.io/v1alpha1", "ApplicationSet", "argocd", "tenant-previews"],
	["argoproj.io/v1alpha1", "Application", "argocd", "tenant-catalog"],
	["source.toolkit.fluxcd.io/v1", "GitRepository", "flux-system", "platform"],
	["kustomize.toolkit.fluxcd.io/v1", "Kustomization", "flux-system", "platform"],
	["helm.toolkit.fluxcd.io/v2", "HelmRelease", "flux-system", "metrics-gateway"],
	["kustomize.toolkit.fluxcd.io/v1", "Kustomization", "flux-system", "infrastructure"],
] as const;

/** Fixture for the GPUI driver: one answer per subject and state of the web mock (ADR 0051). */
export function exportGitopsDefinitions(_clusterContext: string) {
	return {
		templates: gitopsDefinitionTemplates,
		// The fixture replaces the UID with the one the client asked for.
		definitions: OBJECTS.map(([apiVersion, kind, namespace, name]) => gitopsDefinitionStateMock({ apiVersion, kind, namespace, name, uid: "" })),
		answers: GITOPS_DEFINITION_SUBJECTS.flatMap((subject) => GITOPS_DEFINITION_STATES.map((state) => {
			const preview = gitopsDefinitionPreviewMock(subject, state);
			// A preview that rules out a direct change has no review.
			const review = preview.directBlockedReason ? undefined : gitopsDefinitionReviewMock(subject, state);
			return { subject, state, preview, review, run: review && gitopsDefinitionRunMock(review, state) };
		})),
		startChanged: gitopsDefinitionStartChanged,
	};
}
