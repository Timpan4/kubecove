import type { AccessBinding, AccessDifference, AccessExplanation, AccessField, AccessRule } from "@/lib/access-capacity-types";
import type { DeliveryObjectRef } from "@/lib/delivery-types";
import type { RbacAccessReviewTarget } from "@/lib/rbac-types";

// The GPUI client builds the same lines from the same explanation.

/** The fixed line below every explanation. */
export const ACCESS_LIMIT = "Bindings and roles are evidence, not a guarantee. The API server decides each request, and admission can still refuse it.";

const FIELDS = {
	verb: "Verb",
	apiGroup: "API group",
	resource: "Resource",
	resourceName: "Name",
	namespace: "Namespace",
	nonResourceUrl: "URL",
} satisfies Record<AccessField, string>;
const EMPTY = { apiGroup: "core", namespace: "cluster-wide", resourceName: "any name" } satisfies Partial<Record<AccessField, string>>;
const EVIDENCE = {
	matches: "Matches",
	nearly: "Nearly matches",
	roleUnreadable: "Role not read",
	roleMissing: "Role does not exist",
} satisfies Record<AccessBinding["evidence"], string>;

export interface AccessEvidenceItem {
	/** `RoleBinding payments/payments-oncall`. */
	title: string;
	label: string;
	lines: string[];
	open: DeliveryObjectRef;
}

/** The API server allows only what an authorizer allows, so no opinion is not allowed. */
export function decisionLabel(explanation: AccessExplanation): "Allowed" | "Denied" | "Not allowed" | "Not decided" {
	switch (explanation.decision?.outcome) {
		case "allowed": return "Allowed";
		case "denied": return "Denied";
		case "noOpinion": return "Not allowed";
		default: return "Not decided";
	}
}

/** `get deployments.apps/payments-api in payments`. */
export function operationText(target: RbacAccessReviewTarget): string {
	if (target.kind === "nonResource") return `${target.verb} ${target.nonResourceUrl}`;
	const { verb, resource, apiGroup, subresource, name, namespace } = target;
	const object = `${resource}${apiGroup ? `.${apiGroup}` : ""}${subresource ? `/${subresource}` : ""}${name ? ` ${name}` : ""}`;
	return `${verb} ${object} ${namespace ? `in ${namespace}` : "cluster-wide"}`;
}

export function bindingEvidence({ binding, subjects, role, evidence, rule, differences }: AccessBinding): AccessEvidenceItem {
	return {
		title: objectTitle(binding),
		label: EVIDENCE[evidence],
		open: binding,
		lines: [
			`Names ${subjects.map(({ kind, name, namespace }) => `${kind} ${namespace ? `${namespace}/` : ""}${name}`).join(", ")}`,
			`Refers to ${objectTitle(role)}`,
			...(rule ? [`Rule: ${ruleText(rule)}`] : []),
			...differences.map(differenceText),
		],
	};
}

export function roleEvidence({ role, rule, bindingGaps }: AccessExplanation["unboundRoles"][number]): AccessEvidenceItem {
	return {
		title: objectTitle(role),
		label: bindingGaps.length > 0 ? "Binding not known" : "Not bound to you here",
		open: role,
		lines: [`Rule: ${ruleText(rule)}`, ...bindingGaps.map(({ message }) => message)],
	};
}

function objectTitle({ kind, namespace, name }: DeliveryObjectRef): string {
	return `${kind} ${namespace ? `${namespace}/` : ""}${name}`;
}

function ruleText({ verbs, apiGroups, resources, resourceNames, nonResourceUrls }: AccessRule): string {
	if (nonResourceUrls.length > 0) return `${verbs.join(", ")} · ${nonResourceUrls.join(", ")}`;
	const groups = apiGroups.map((group) => group || "core").join(", ");
	return `${verbs.join(", ")} · ${groups}/${resources.join(", ")}${resourceNames.length > 0 ? ` · only ${resourceNames.join(", ")}` : ""}`;
}

function differenceText({ field, wanted, allowed }: AccessDifference): string {
	const empty = field === "apiGroup" || field === "namespace" || field === "resourceName" ? EMPTY[field] : "none";
	return `${FIELDS[field]}: needs ${wanted || empty}, has ${allowed.map((value) => value || empty).join(", ") || empty}`;
}
