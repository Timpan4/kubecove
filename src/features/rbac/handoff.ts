import type { RbacAccessReviewIdentity, RbacAccessReviewTarget } from "@/lib/types";
import type { ResourceSummary } from "@/lib/types";
import { builtinTarget } from "@/features/resources/targetCatalog";

export const OPEN_RBAC_VERIFIER_EVENT = "kubecove:open-rbac-verifier";

export interface RbacVerifierHandoff {
	target: RbacAccessReviewTarget;
	identity?: RbacAccessReviewIdentity;
	sourceLabel?: string;
}

declare global {
	interface WindowEventMap {
		"kubecove:open-rbac-verifier": CustomEvent<RbacVerifierHandoff>;
	}
}

export function requiredPermissionForResource(resource: ResourceSummary, verb: string): RbacAccessReviewTarget | null {
	const api = resource.apiVersion;
	if (api !== undefined && !/^[^/\s]+(?:\/[^/\s]+)?$/.test(api)) return null;
	const group = api?.includes("/") ? api.split("/")[0] : "";
	if (api && resource.group !== undefined && resource.group.trim() !== group) return null;
	const descriptor = builtinTarget(resource);
	const plural = resource.plural?.trim() || descriptor?.plural;
	const operation = verb.trim();
	if (!plural || !operation) return null;
	const namespace = resource.namespace?.trim() || null;
	const namespaced = resource.namespaced ?? descriptor?.namespaced;
	if (namespaced === true && namespace === null) return null;
	const apiGroup = resource.group?.trim() ?? group;
	return { kind: "resource", verb: operation, apiGroup, resource: plural, namespace: namespaced === false ? null : namespace, name: resource.name };
}

export interface RbacHandoffStep {
	/** Key of the last handoff applied. Clearing the handoff resets it to "". */
	key: string;
	apply: boolean;
}

/**
 * Decides whether a handoff populates the verifier form. The same action applies again
 * only after the pending handoff clears, so a repeated click repopulates an edited form.
 */
export function stepRbacHandoff(appliedKey: string, handoff: RbacVerifierHandoff | undefined): RbacHandoffStep {
	if (!handoff) return { key: "", apply: false };
	const key = JSON.stringify(handoff);
	return { key, apply: key !== appliedKey };
}

export function openRbacVerifier(handoff: RbacVerifierHandoff): void {
	if (globalThis.window === undefined) return;
	window.dispatchEvent(new CustomEvent<RbacVerifierHandoff>(OPEN_RBAC_VERIFIER_EVENT, { detail: handoff }));
}

export function onOpenRbacVerifier(listener: (handoff: RbacVerifierHandoff) => void): () => void {
	if (globalThis.window === undefined) return () => {};
	const handle = (event: CustomEvent<RbacVerifierHandoff>) => listener(event.detail);
	window.addEventListener(OPEN_RBAC_VERIFIER_EVENT, handle);
	return () => window.removeEventListener(OPEN_RBAC_VERIFIER_EVENT, handle);
}
