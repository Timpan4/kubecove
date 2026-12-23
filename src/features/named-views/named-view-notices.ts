import { isCustomResourceKind, kindKey, kindLabel } from "@/lib/kind-identity";
import { lostContextReason, type NamedView, namedViewContexts, type TemporaryContext } from "@/lib/named-views";
import type { ResourceKindSelection } from "@/lib/types";

export interface NamespaceNames {
	failed: boolean;
	/** Null until the list has been read. */
	names: ReadonlySet<string> | null;
}

interface NamedViewEvidence {
	workspaceContexts: readonly string[];
	/** The contexts whose rows show. Empty means every workspace context. */
	contextFilter: readonly string[];
	temporaryContext: TemporaryContext | null;
	/** The workspace's own namespaces. Empty means every namespace. */
	workspaceNamespaces: readonly string[];
	namespaceNames: ReadonlyMap<string, NamespaceNames>;
	selectedNamespaces: readonly string[];
	customResourcesEnabled: boolean;
	/** The kinds the clusters serve, or null while they load or after a failed read. */
	servedKinds: readonly ResourceKindSelection[] | null;
	/** Whether the saved GitOps owner is applied but no row that was read has it. */
	ownerMissing: boolean;
	/** The saved sort column that no row has, while the table sorts by name instead. */
	lostSortColumn: string | null;
}

/**
 * What an opened view names but cannot show. The scope never widens to make up
 * for these, so each one explains rows that are missing.
 */
export function namedViewNotices(view: NamedView, evidence: NamedViewEvidence): string[] {
	const notices: string[] = [];
	const { missing } = namedViewContexts(view, evidence.workspaceContexts);
	for (const context of missing) notices.push(`${lostContextReason(context, evidence.temporaryContext)}, so its resources are not shown.`);
	const shownContexts = evidence.workspaceContexts.filter((context) => !evidence.contextFilter.length || evidence.contextFilter.includes(context));
	const limits = evidence.workspaceNamespaces;
	for (const namespace of evidence.selectedNamespaces) {
		if (limits.length && !limits.includes(namespace)) {
			notices.push(`Namespace "${namespace}" is not in this workspace, so its resources are not shown.`);
			continue;
		}
		const lists = shownContexts.map((context) => evidence.namespaceNames.get(context));
		if (lists.some((list) => list?.names?.has(namespace))) continue;
		if (lists.some((list) => list?.failed)) notices.push(`Namespace "${namespace}" could not be checked, because the namespace list could not be read.`);
		else if (lists.length && lists.every((list) => list?.names)) notices.push(`Namespace "${namespace}" was not found.`);
	}
	if (limits.length && !evidence.selectedNamespaces.length) {
		notices.push(`This workspace is limited to ${limits.join(", ")}, so other namespaces are not shown.`);
	}
	for (const kind of view.kinds.filter(isCustomResourceKind)) {
		if (!evidence.customResourcesEnabled) notices.push(`Custom Resources are off, so ${kindLabel(kind)} was not read.`);
		else if (evidence.servedKinds && !evidence.servedKinds.some((served) => kindKey(served) === kindKey(kind))) notices.push(`Kind ${kindLabel(kind)} was not found.`);
	}
	if (evidence.ownerMissing) notices.push("No row that was read has the saved GitOps owner.");
	if (evidence.lostSortColumn) notices.push(`No row that was read has the column "${evidence.lostSortColumn}", so rows are sorted by name.`);
	return notices;
}
