import { isBoolean } from "@/lib/type-guards";
import type {
	ResourceSummary,
	YamlApplyPreview,
	YamlApplyRequest,
	YamlApplyResult,
	YamlEncoding,
} from "@/lib/types";

export function isYamlDraftBlocking({
	applying,
	editing,
	draft,
	base,
}: {
	applying: boolean;
	editing: boolean;
	draft: string;
	base: string;
}): boolean {
	return applying || (editing && draft !== base);
}

export function isYamlApplyDisabled(resource: ResourceSummary): string | null {
	if (resource.kind === "HorizontalPodAutoscaler" && resource.apiVersion?.startsWith("autoscaling/")) return "HorizontalPodAutoscaler is read-only.";
	if (resource.kind === "PodDisruptionBudget" && resource.apiVersion?.startsWith("policy/")) return "PodDisruptionBudget is read-only.";
	if (resource.kind === "ResourceQuota" && resource.apiVersion === "v1") return "ResourceQuota is read-only.";
	if (resource.kind === "NetworkPolicy" && resource.apiVersion === "networking.k8s.io/v1") return "NetworkPolicy is read-only.";
	return resource.kind === "Secret" && (resource.apiVersion ?? "v1") === "v1"
		? "Secret YAML apply is disabled to avoid exposing sensitive data."
		: null;
}

export function buildYamlApplyRequest({
	resource,
	kubeconfigSourceKey,
	yaml,
	yamlEncoding,
	forceConflicts,
}: {
	resource: ResourceSummary;
	kubeconfigSourceKey?: string;
	yaml: string;
	yamlEncoding?: YamlEncoding;
	forceConflicts: boolean;
}): YamlApplyRequest {
	return {
		clusterContext: resource.cluster,
		kubeconfigEnvVar: kubeconfigSourceKey,
		kind: resource.kind,
		apiVersion: resource.apiVersion,
		group: resource.group,
		version: resource.version,
		plural: resource.plural,
		namespaced: resource.namespaced,
		name: resource.name,
		namespace: resource.namespace,
		yaml,
		yamlEncoding,
		forceConflicts,
	};
}

export function sameYamlApplyRequest(
	left: YamlApplyRequest,
	right: YamlApplyRequest,
): boolean {
	return (
		left.clusterContext === right.clusterContext &&
		left.kubeconfigEnvVar === right.kubeconfigEnvVar &&
		left.kind === right.kind &&
		left.apiVersion === right.apiVersion &&
		left.group === right.group &&
		left.version === right.version &&
		left.plural === right.plural &&
		left.namespaced === right.namespaced &&
		left.name === right.name &&
		left.namespace === right.namespace &&
		left.yaml === right.yaml &&
		left.yamlEncoding === right.yamlEncoding &&
		left.forceConflicts === right.forceConflicts
	);
}

export function reviewedYamlApplyRequest(
	request: YamlApplyRequest,
	preview: YamlApplyPreview,
): YamlApplyRequest {
	return {
		...request,
		expectedUid: preview.uid,
		expectedResourceVersion: preview.resourceVersion,
	};
}

export function resolveYamlForceConflicts<Override>(
	override: Override,
	fallback: boolean,
): boolean {
	return isBoolean(override) ? override : fallback;
}

export function yamlApplyTargetLabel(resource: ResourceSummary): string {
	return [
		resource.cluster,
		resource.namespace ?? "cluster",
		resource.kind,
		resource.name,
	].join(" / ");
}

export function yamlAppliedMessage(result: YamlApplyResult, forceConflicts: boolean): string {
	return `${result.target.kind}/${result.target.name} applied${forceConflicts ? " with force-conflicts" : ""}.`;
}

export function yamlForceConflictsReview(forceConflicts: boolean): string {
	return forceConflicts
		? "Enabled. If fields conflict, applying this reviewed result takes ownership of those fields from other field managers."
		: "Disabled. Existing field ownership remains enforced.";
}

export function yamlForceConflictsSource(
	globalEnabled: boolean,
	forceConflictsEnabled: boolean,
): string {
	if (globalEnabled) return "Global YAML setting";
	if (forceConflictsEnabled) return "Current-resource override";
	return "Not enabled";
}
