import type {
	RbacBindingSummary,
	RbacInspectionSummary,
	RbacRiskIndicator,
	RbacRoleSummary,
	RbacRuleSummary,
	RbacSubjectSummary,
	ServiceAccountSummary,
} from "@/lib/types";
import type { WorkspaceRbacReview } from "@/lib/workspace-model";
import { buildRbacBindingIndex, type RbacBindingIndex, type RbacCockpitItem, referencedRole } from "./cockpitModel";
import { bindingSources, isRbacRoleSummary } from "./queueModel";
import type { RbacView } from "./surfaceModel";

export const REVIEWABLE_RBAC_CATEGORIES = [
	"Roles",
	"Cluster Roles",
	"Bindings",
	"Service Accounts",
] as const;

export type ReviewableRbacCategory = (typeof REVIEWABLE_RBAC_CATEGORIES)[number];
export type RbacReviewDisposition = WorkspaceRbacReview["disposition"];
export type RbacReviewStatus = "active" | "stale" | "none";
export type RbacReviewRecord = WorkspaceRbacReview;
export type RbacReviewRecordInput = RbacReviewRecord;

export function findRbacReviewRecord(
	records: RbacReviewRecord[],
	clusterContext: string,
	objectKey: string,
): RbacReviewRecord | undefined {
	return records.find(
		(candidate) =>
			candidate.clusterContext === clusterContext &&
			candidate.objectKey === objectKey,
	);
}

export function isReviewableRbacCategory(category: RbacView): category is ReviewableRbacCategory {
	return REVIEWABLE_RBAC_CATEGORIES.some((reviewable) => reviewable === category);
}

export function buildRbacEvidenceFingerprint(
	inspection: RbacInspectionSummary,
	entry: RbacCockpitItem,
	index?: RbacBindingIndex,
): string | undefined {
	if (!isReviewableRbacCategory(entry.category)) return undefined;
	return `rbac-v1-${fnv1a(JSON.stringify(evidenceFor(inspection, entry, index)))}`;
}

export function reviewStatus(
	record: RbacReviewRecord | undefined,
	inspection: RbacInspectionSummary,
	entry: RbacCockpitItem,
	index?: RbacBindingIndex,
): RbacReviewStatus {
	if (!record) return "none";
	const fingerprint = buildRbacEvidenceFingerprint(inspection, entry, index);
	return record.clusterContext === inspection.cluster &&
		record.objectKey === entry.key &&
		fingerprint === record.evidenceFingerprint
		? "active"
		: "stale";
}

export function rbacReviewSubjectLabels(
	inspection: RbacInspectionSummary,
	entry: RbacCockpitItem,
	index?: RbacBindingIndex,
): string[] {
	if (!isReviewableRbacCategory(entry.category)) return [];
	if (entry.category === "Service Accounts" && isServiceAccountSummary(entry.item)) {
		const account = entry.item;
		return [subjectLabel({ kind: "ServiceAccount", name: account.name, namespace: account.namespace })];
	}
	const bindings = entry.category === "Bindings" && isRbacBindingSummary(entry.item)
		? [entry.item]
		: isRbacRoleSummary(entry.item) ? bindingSources(index ?? buildRbacBindingIndex(inspection), entry) : [];
	return Array.from(new Set(bindings.flatMap((binding) => binding.subjects.map(subjectLabel)))).sort();
}

export function upsertRbacReviewRecord(
	records: RbacReviewRecord[],
	input: RbacReviewRecordInput,
): RbacReviewRecord[] {
	const record = normalizedReviewRecord(input);
	const index = records.findIndex((candidate) =>
		candidate.clusterContext === record.clusterContext && candidate.objectKey === record.objectKey,
	);
	if (index < 0) return [...records, record];
	return records.map((candidate, candidateIndex) => candidateIndex === index ? record : candidate);
}

export function removeRbacReviewRecord(
	records: RbacReviewRecord[],
	clusterContext: string,
	objectKey: string,
): RbacReviewRecord[] {
	return records.filter((record) => record.clusterContext !== clusterContext || record.objectKey !== objectKey);
}

function normalizedReviewRecord(input: RbacReviewRecordInput): RbacReviewRecord {
	const note = input.note.trim();
	if (!note) throw new Error("RBAC review note must not be empty.");
	return { ...input, note };
}

function evidenceFor(inspection: RbacInspectionSummary, entry: RbacCockpitItem, index?: RbacBindingIndex) {
	const common = {
		cluster: inspection.cluster,
		objectKey: entry.key,
		category: entry.category,
		identity: { kind: entry.kind, namespace: entry.namespace ?? null, name: entry.name },
		scope: entry.namespace ?? "cluster",
		risks: normalizedRisks(entry.risks),
	};
	if ((entry.category === "Roles" || entry.category === "Cluster Roles") && isRbacRoleSummary(entry.item)) {
		const role = entry.item;
		return {
			...common,
			role: normalizedRole(role),
			bindingPaths: sortByJson(bindingSources(index ?? buildRbacBindingIndex(inspection), entry)
				.map((binding) => normalizedBinding(binding, role))),
		};
	}
	if (entry.category === "Bindings" && isRbacBindingSummary(entry.item)) {
		const binding = entry.item;
		const role = index ? referencedRole(index.rolesByReference, binding) : roleForBinding(inspection, binding);
		return { ...common, binding: normalizedBinding(binding, role) };
	}
	if (entry.category === "Service Accounts" && isServiceAccountSummary(entry.item)) {
		const account = entry.item;
		const bindingIndex = index ?? buildRbacBindingIndex(inspection);
		return {
			...common,
			serviceAccount: {
				automountToken: account.automountToken ?? null,
				secretsCount: account.secretsCount,
				imagePullSecretsCount: account.imagePullSecretsCount,
				inheritedPaths: sortByJson(bindingSources(bindingIndex, entry)
					.map((binding) => normalizedBinding(binding, referencedRole(bindingIndex.rolesByReference, binding)))),
			},
		};
	}
	return common;
}

function roleForBinding(inspection: RbacInspectionSummary, binding: RbacBindingSummary): RbacRoleSummary | undefined {
	const roles = binding.roleRefKind === "Role" ? inspection.roles : inspection.clusterRoles;
	return roles.find((role) =>
		role.name === binding.roleRefName &&
		(binding.roleRefKind !== "Role" || role.namespace === binding.namespace),
	);
}

function normalizedBinding(binding: RbacBindingSummary, role: RbacRoleSummary | undefined) {
	return {
		identity: { kind: binding.kind, namespace: binding.namespace ?? null, name: binding.name },
		roleRef: { kind: binding.roleRefKind, name: binding.roleRefName },
		subjects: sortByJson(binding.subjects.map(normalizedSubject)),
		risks: normalizedRisks(binding.risks),
		inheritedRole: role ? normalizedRole(role) : { missing: true },
	};
}

function normalizedRole(role: RbacRoleSummary) {
	return {
		identity: { kind: role.kind, namespace: role.namespace ?? null, name: role.name },
		rules: sortByJson(role.rules.map(normalizedRule)),
		risks: normalizedRisks(role.risks),
	};
}

function normalizedRule(rule: RbacRuleSummary) {
	return {
		verbs: [...rule.verbs].sort(),
		apiGroups: [...rule.apiGroups].sort(),
		resources: [...rule.resources].sort(),
		resourceNames: [...rule.resourceNames].sort(),
		nonResourceUrls: [...rule.nonResourceUrls].sort(),
		risks: normalizedRisks(rule.risks),
	};
}

function normalizedSubject(subject: RbacSubjectSummary) {
	return { kind: subject.kind, namespace: subject.namespace ?? null, name: subject.name };
}

function subjectLabel(subject: RbacSubjectSummary): string {
	return subject.namespace ? `${subject.kind}:${subject.namespace}/${subject.name}` : `${subject.kind}:${subject.name}`;
}

function normalizedRisks(risks: RbacRiskIndicator[]) {
	return sortByJson(risks.map((risk) => ({ level: risk.level, label: risk.label, reason: risk.reason })));
}

/** Sorts by serialized value, serializing each item once. */
function sortByJson<Item>(items: Item[]): Item[] {
	if (items.length < 2) return items;
	return items
		.map((item) => ({ item, json: JSON.stringify(item) }))
		.sort((left, right) => (left.json < right.json ? -1 : left.json > right.json ? 1 : 0))
		.map(({ item }) => item);
}

function isRbacBindingSummary(
	item: RbacCockpitItem["item"],
): item is RbacBindingSummary {
	return "roleRefKind" in item;
}

function isServiceAccountSummary(
	item: RbacCockpitItem["item"],
): item is ServiceAccountSummary {
	return "automountToken" in item || "imagePullSecretsCount" in item;
}

/** 64-bit FNV-1a over UTF-16 code units, in base 36. */
function fnv1a(value: string): string {
	// The hash is held as two 32-bit halves, because a BigInt step allocates for every character.
	let high = 0xcbf29ce4;
	let low = 0x84222325;
	for (let index = 0; index < value.length; index += 1) {
		low = (low ^ value.charCodeAt(index)) >>> 0;
		// The prime is 2^40 + 0x1b3. Every product stays below 2^53, so it is exact.
		const product = low * 0x1b3;
		high = (high * 0x1b3 + Math.floor(product / 0x100000000) + ((low << 8) >>> 0)) >>> 0;
		low = product >>> 0;
	}
	return ((BigInt(high) << 32n) | BigInt(low)).toString(36);
}
