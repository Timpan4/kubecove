import type { GitOpsOwnerSummary, ResourceSummary } from "./types";

export interface GitOpsOwnershipPresentation {
	filterKey: string;
	filterKeys: string[];
	label: string;
	ownerName: string;
	searchTerms: string[];
	details: Array<{ label: string; value: string }>;
}

export interface GitOpsOwnershipFilter {
	key: string;
	label: string;
}

const isArgoOwner = (owner: GitOpsOwnerSummary) => owner.provider === "argo" && owner.kind === "Application";
const isFluxOwner = (owner: GitOpsOwnerSummary) =>
	owner.provider === "flux" && (owner.kind === "Kustomization" || owner.kind === "HelmRelease");

/** Only owners of a known provider kind with a name are shown. */
const isPresentable = (owner: GitOpsOwnerSummary) =>
	(isArgoOwner(owner) || isFluxOwner(owner)) && Boolean(owner.name.trim());

const isPartialOwner = (owner: GitOpsOwnerSummary) => owner.partial ?? owner.confidence !== "inventory";

const ownerFilterKey = (owner: GitOpsOwnerSummary) =>
	[owner.provider, owner.kind, owner.namespace ?? "", owner.name].join(":");

const ownerDisplayName = (owner: GitOpsOwnerSummary) =>
	owner.provider === "flux" && owner.namespace ? `${owner.namespace}/${owner.name}` : owner.name;

const ownerSourceLabel = (owner: GitOpsOwnerSummary) =>
	owner.provider === "argo"
		? `Owned by Argo CD: ${owner.name}`
		: `Owned by Flux ${owner.kind}: ${ownerDisplayName(owner)}`;

const ownerLabel = (owner: GitOpsOwnerSummary) =>
	isPartialOwner(owner) ? `${ownerSourceLabel(owner)} (partial evidence)` : ownerSourceLabel(owner);

/** The row's own GitOps owner: the backend's, or an owner built from its Argo CD name annotation. GPUI: `owner_ref` in `gpui/src/model.rs`. */
function effectiveGitOpsOwner(
	resource: Pick<ResourceSummary, "gitOpsOwner" | "argoApp">,
): GitOpsOwnerSummary | undefined {
	if (resource.gitOpsOwner) return resource.gitOpsOwner;
	const name = resource.argoApp?.trim();
	return name
		? {
				provider: "argo",
				kind: "Application",
				name,
				confidence: "metadata",
				provenance: "argocd-name-annotation",
				partial: true,
			}
		: undefined;
}

/** The owner `gitOpsOwnership` describes. List paths read it directly instead of building every row's presentation. */
export function presentedOwner(
	resource: Pick<ResourceSummary, "gitOpsOwner" | "argoApp">,
): GitOpsOwnerSummary | undefined {
	const owner = effectiveGitOpsOwner(resource);
	return owner && isPresentable(owner) ? owner : undefined;
}

/** Whether `gitOpsOwnership` finds an owner. */
export function hasGitOpsOwnership(resource: Pick<ResourceSummary, "gitOpsOwner" | "argoApp">): boolean {
	return resource.gitOpsOwner ? isPresentable(resource.gitOpsOwner) : Boolean(resource.argoApp?.trim());
}

export function gitOpsOwnership(
	resource: Pick<ResourceSummary, "gitOpsOwner" | "argoApp">,
): GitOpsOwnershipPresentation | null {
	const owner = presentedOwner(resource);
	if (!owner) return null;
	const filterKey = ownerFilterKey(owner);
	const evidence = evidenceLabel(owner);

	return {
		ownerName: ownerDisplayName(owner),
		label: ownerLabel(owner),
		filterKey,
		filterKeys: isArgoOwner(owner) ? [filterKey, owner.name] : [filterKey],
		searchTerms: [
			owner.provider,
			owner.kind,
			owner.name,
			owner.namespace,
			owner.confidence,
			owner.provenance,
		].filter((value): value is string => Boolean(value)),
		details: [
			{ label: "GitOps", value: ownerSourceLabel(owner) },
			{ label: "Evidence", value: isPartialOwner(owner) ? `${evidence} (partial)` : evidence },
		],
	};
}

// In a view of several contexts, owners and Helm releases belong to their row's
// context: the same Argo CD Application in two clusters is two groups and two
// filters. GPUI: `in_context` and `OwnerRef::filter_key` in `gpui/src/model.rs`.
const inContextLabel = (label: string, resource: Pick<ResourceSummary, "cluster">, multiContext: boolean) =>
	multiContext ? `${label} · ${resource.cluster}` : label;
const inContextKey = (key: string, resource: Pick<ResourceSummary, "cluster">, multiContext: boolean) =>
	multiContext ? `${resource.cluster}:${key}` : key;

/** The owner filter keys a row matches. The Argo CD Application name stays a key in every context, for filters set by name. */
export function gitOpsOwnershipFilterKeys(
	resource: Pick<ResourceSummary, "cluster">,
	owner: GitOpsOwnerSummary,
	multiContext = false,
): string[] {
	const key = inContextKey(ownerFilterKey(owner), resource, multiContext);
	return isArgoOwner(owner) ? [key, owner.name] : [key];
}

export function gitOpsOwnershipFilters(
	resources: ResourceSummary[],
	multiContext = false,
): GitOpsOwnershipFilter[] {
	// The last row of a key decides its label, so labels wait until every row is read.
	const filters = new Map<string, { owner: GitOpsOwnerSummary; resource: ResourceSummary }>();
	for (const resource of resources) {
		const owner = presentedOwner(resource);
		if (!owner) continue;
		const key = inContextKey(ownerFilterKey(owner), resource, multiContext);
		const filter = filters.get(key);
		if (filter) {
			filter.owner = owner;
			filter.resource = resource;
		} else filters.set(key, { owner, resource });
	}
	return Array.from(filters, ([key, { owner, resource }]) => ({
		key,
		label: inContextLabel(ownerLabel(owner), resource, multiContext),
	})).sort((a, b) => a.label.localeCompare(b.label));
}

export function gitOpsOwnershipGroupLabel(resource: ResourceSummary, multiContext = false): string {
	return gitOpsOwnershipGroup(resource, multiContext).label;
}

/// Rank orders ownership groups: GitOps-owned, then Helm, then no evidence.
export interface GitOpsOwnershipGroup {
	label: string;
	rank: number;
}

export function gitOpsOwnershipGroup(resource: ResourceSummary, multiContext = false): GitOpsOwnershipGroup {
	const owner = presentedOwner(resource);
	if (owner) return { label: inContextLabel(ownerLabel(owner), resource, multiContext), rank: 0 };
	if (resource.helmRelease)
		return { label: inContextLabel(`Helm release: ${resource.helmRelease}`, resource, multiContext), rank: 1 };
	return {
		label: resource.gitOpsOwnershipPartial
			? "No GitOps ownership evidence (partial coverage)"
			: "No GitOps ownership evidence",
		rank: 2,
	};
}

/**
 * `gitOpsOwnershipGroup` for a pass over many rows. Rows with equal labels get
 * the same object, so callers can compare groups instead of label text, and a
 * label is built once per distinct owner instead of once per row.
 */
export function createGitOpsOwnershipGrouper(multiContext: boolean): (resource: ResourceSummary) => GitOpsOwnershipGroup {
	interface OwnerGroup {
		owner: GitOpsOwnerSummary | undefined;
		cluster: string;
		group: GitOpsOwnershipGroup;
	}
	const byLabel = new Map<string, GitOpsOwnershipGroup>();
	const byOwnerName = new Map<string, OwnerGroup[]>();
	const byRelease = new Map<string, OwnerGroup[]>();
	const ungrouped: (GitOpsOwnershipGroup | undefined)[] = [];
	const intern = (resource: ResourceSummary) => {
		const group = gitOpsOwnershipGroup(resource, multiContext);
		const known = byLabel.get(group.label);
		if (known) return known;
		byLabel.set(group.label, group);
		return group;
	};
	return (resource) => {
		const owner = presentedOwner(resource);
		if (!owner && !resource.helmRelease) {
			const slot = resource.gitOpsOwnershipPartial ? 1 : 0;
			const group = ungrouped[slot] ?? intern(resource);
			ungrouped[slot] = group;
			return group;
		}
		const index = owner ? byOwnerName : byRelease;
		const name = owner?.name ?? resource.helmRelease ?? "";
		let known = index.get(name);
		if (!known) {
			known = [];
			index.set(name, known);
		}
		for (const entry of known) {
			if (multiContext && entry.cluster !== resource.cluster) continue;
			if (entry.owner === owner || (entry.owner && owner && sameOwnerLabel(entry.owner, owner))) return entry.group;
		}
		const group = intern(resource);
		known.push({ owner, cluster: resource.cluster, group });
		return group;
	};
}

/** For two owners of one name: whether every part of `ownerLabel` agrees. */
function sameOwnerLabel(left: GitOpsOwnerSummary, right: GitOpsOwnerSummary): boolean {
	return left.provider === right.provider
		&& left.kind === right.kind
		&& (left.namespace ?? "") === (right.namespace ?? "")
		&& isPartialOwner(left) === isPartialOwner(right);
}

/** The owner name of a filter key, with or without the `cluster:` prefix of a multi-context view. */
export function gitOpsOwnershipFilterValue(filter: string): string {
	const parts = filter.split(":");
	const [provider, kind, , name] = parts.slice(-4);
	return parts.length >= 4 && provider && kind && name ? name : filter;
}

const inheritedRows = new WeakMap<ResourceSummary, { ownerKey: string | undefined; row: ResourceSummary }>();

/**
 * For each row, the index of the row its `ownerRef` names, or -1. Owners are
 * matched within one cluster and namespace, so a Pod never inherits a same-named
 * owner from another context. The last row of an identity wins.
 */
function ownerIndexes(resources: ResourceSummary[]): Int32Array | null {
	if (!resources.some((resource) => resource.ownerRef)) return null;
	const names = new Map<string, Map<string, Map<string, number>>>();
	const scope = ({ cluster, namespace }: ResourceSummary) => {
		let namespaces = names.get(cluster);
		if (!namespaces) {
			namespaces = new Map();
			names.set(cluster, namespaces);
		}
		let scoped = namespaces.get(namespace ?? "");
		if (!scoped) {
			scoped = new Map();
			namespaces.set(namespace ?? "", scoped);
		}
		return scoped;
	};
	for (let index = 0; index < resources.length; index++) scope(resources[index]).set(resources[index].name, index);
	const owners = new Int32Array(resources.length).fill(-1);
	let found = false;
	for (let index = 0; index < resources.length; index++) {
		const resource = resources[index];
		if (!resource.ownerRef) continue;
		const owner = scope(resource).get(resource.ownerRef);
		if (owner === undefined) continue;
		owners[index] = owner;
		found = true;
	}
	return found ? owners : null;
}

/** For each row, the index of its nearest ancestor that has a GitOps owner, or -1. Ownership cycles end without one. */
function nearestOwned(owners: Int32Array, owned: Uint8Array): Int32Array {
	const unresolved = -2;
	const nearest = new Int32Array(owners.length).fill(unresolved);
	const path: number[] = [];
	for (let start = 0; start < owners.length; start++) {
		let index = start;
		let result = unresolved;
		while (result === unresolved) {
			// Revisiting a row of this path reads this -1 and ends the cycle.
			nearest[index] = -1;
			path.push(index);
			const owner = owners[index];
			if (owner < 0 || owned[owner]) result = owner;
			else {
				result = nearest[owner];
				index = owner;
			}
		}
		for (const visited of path) nearest[visited] = result;
		path.length = 0;
	}
	return nearest;
}

export function inheritGitOpsOwnership(resources: ResourceSummary[]): ResourceSummary[] {
	const owners = ownerIndexes(resources);
	if (!owners) return resources;

	const owned = new Uint8Array(resources.length);
	for (let index = 0; index < resources.length; index++) owned[index] = hasGitOpsOwnership(resources[index]) ? 1 : 0;
	const nearest = nearestOwned(owners, owned);
	// Rows of one owner share its effective GitOps owner and that owner's key.
	const inherited = new Map<number, { gitOpsOwner: GitOpsOwnerSummary | undefined; ownerKey: string | undefined }>();
	return resources.map((resource, index) => {
		if (owned[index]) return resource;
		const ancestor = nearest[index];
		if (ancestor < 0) return resource;
		let source = inherited.get(ancestor);
		if (!source) {
			// An owner known only by its annotation has no `gitOpsOwner`, so the row takes the effective one.
			const gitOpsOwner = effectiveGitOpsOwner(resources[ancestor]);
			source = { gitOpsOwner, ownerKey: JSON.stringify(gitOpsOwner) };
			inherited.set(ancestor, source);
		}
		const cached = inheritedRows.get(resource);
		if (cached && cached.ownerKey === source.ownerKey) return cached.row;
		const row = { ...resource, gitOpsOwner: source.gitOpsOwner };
		inheritedRows.set(resource, { ownerKey: source.ownerKey, row });
		return row;
	});
}

function evidenceLabel(owner: GitOpsOwnerSummary): string {
	switch (owner.provenance) {
		case "argocd-name-annotation":
			return "Argo CD name annotation";
		case "argocd-tracking-annotation":
			return "Argo CD tracking annotation";
		case "argocd-application-label":
			return "Argo CD Application label";
		case "flux-kustomization-labels":
			return "Flux Kustomization labels";
		case "flux-helmrelease-labels":
			return "Flux HelmRelease labels";
		default:
			return owner.confidence === "inventory"
				? "Flux inventory"
				: `${owner.confidence} metadata`;
	}
}
