import type { DefinitionPreview, DefinitionRequest, DefinitionReview, DefinitionReviewRequest, DefinitionState, DefinitionStateRequest, DefinitionTemplate } from "./gitops-definitions-types";
import { cancellableArg, sanitizeKubeconfigRequest } from "./tauri-args";
import type { TauriClient } from "./tauri-runtime";
import type { CancellableRequest } from "./types";

/** Starting points for a new definition. They read nothing from a cluster. */
export async function listGitopsDefinitionTemplates(client: TauriClient): Promise<DefinitionTemplate[]> {
	return client.invoke<DefinitionTemplate[]>("list_gitops_definition_templates");
}

/** Reads one live definition as the start of a draft, and where it is really changed. */
export async function getGitopsDefinition(client: TauriClient, request: DefinitionStateRequest): Promise<DefinitionState> {
	return client.invoke<DefinitionState>("get_gitops_definition", { request: sanitizeKubeconfigRequest(request) });
}

/** Validates a draft or a retirement and finds everything it reaches. Read-only, and it makes no review. */
export async function previewGitopsDefinition(client: TauriClient, request: DefinitionRequest, cancellable?: CancellableRequest): Promise<DefinitionPreview> {
	return client.invoke<DefinitionPreview>("preview_gitops_definition", { request: sanitizeKubeconfigRequest(request), ...cancellableArg(cancellable) });
}

/** Reviews the direct change as a Plan and replaces the pending Plan review. Confirm it with `startPlan`. */
export async function reviewGitopsDefinition(client: TauriClient, request: DefinitionReviewRequest, cancellable?: CancellableRequest): Promise<DefinitionReview> {
	return client.invoke<DefinitionReview>("review_gitops_definition", {
		request: { ...request, definition: sanitizeKubeconfigRequest(request.definition) },
		...cancellableArg(cancellable),
	});
}
