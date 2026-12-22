import { createGitOpsOwnershipGrouper } from "@/lib/gitops-ownership-evidence";
import { resourceKey } from "@/lib/resource-identity";
import type { ResourceSummary } from "@/lib/types";
import { pageGitOpsGroupCounts, pageTypeGroupCounts } from "./grouping";
import {
	formatResourceTypeGroupLabel,
	ownershipGroupKey,
	resourceGroupCollapseKey,
	resourceTypeGroupCollapseKey,
	typeGroupKey,
} from "./helpers";
import type {
	ResourceTableEntry,
	ResourceTablePage,
} from "./resourceTableTypes";

export function buildResourceTableEntries(
	page: ResourceTablePage,
	collapsedGroups: Set<string>,
	selectedResource?: ResourceSummary | null,
): ResourceTableEntry[] {
	if (page.grouping === "flat" || (page.grouping === "owner" && !page.groupedByGitOps)) {
		return page.pageRows.map((resource) => ({ type: "resource", key: resourceKey(resource), resource }));
	}
	const showKinds = page.grouping === "ownerKind";
	const selected =
		selectedResource && collapsedGroups.size
			? page.rowForResource(selectedResource)
			: undefined;
	const { pageRows, groupedByGitOps, multiContext } = page;
	const selectedGroup = selected
		? resourceGroupCollapseKey(selected, multiContext)
		: null;
	const selectedType = showKinds && selected
		? resourceTypeGroupCollapseKey(selected, groupedByGitOps, multiContext)
		: null;
	const groupCounts = pageGitOpsGroupCounts(pageRows, groupedByGitOps, multiContext);
	const typeCounts = showKinds ? pageTypeGroupCounts(pageRows, groupedByGitOps, multiContext) : null;
	const groupFor = createGitOpsOwnershipGrouper(multiContext);
	const entries: ResourceTableEntry[] = [];
	let previousTypeLabel: string | null = null;
	let previousGroupLabel: string | null = null;
	for (const resource of pageRows) {
		const groupLabel = groupFor(resource).label;
		const typeLabel = showKinds ? formatResourceTypeGroupLabel(resource) : "";
		const typeKey = showKinds ? typeGroupKey(groupedByGitOps ? groupLabel : "", typeLabel) : "";
		const groupKey = ownershipGroupKey(groupLabel);
		const groupCollapsed =
			groupedByGitOps &&
			groupKey !== selectedGroup &&
			collapsedGroups.has(groupKey);
		const typeCollapsed =
			showKinds && typeKey !== selectedType && collapsedGroups.has(typeKey);
		const showGroup = groupedByGitOps && previousGroupLabel !== groupLabel;
		const showType = showKinds && (showGroup || previousTypeLabel !== typeLabel);
		if (showGroup)
			entries.push({
				type: "group",
				key: groupKey,
				label: groupLabel,
				count: groupCounts.get(groupLabel) ?? 0,
				collapsed: groupCollapsed,
			});
		if (typeCounts && showType && !groupCollapsed)
			entries.push({
				type: "type",
				key: typeKey,
				label: typeLabel,
				kind: resource.kind,
				count: typeCounts.get(typeKey) ?? 0,
				collapsed: typeCollapsed,
			});
		if (!groupCollapsed && !typeCollapsed)
			entries.push({ type: "resource", key: resourceKey(resource), resource });
		previousTypeLabel = typeLabel;
		previousGroupLabel = groupLabel;
	}
	return entries;
}

/** Retain entries only for the current page, including unchanged group headers. */
export function createResourceTableEntryBuilder() {
	let previous = new Map<string, ResourceTableEntry>();
	let previousEntries: ResourceTableEntry[] = [];
	return (
		page: ResourceTablePage,
		collapsed: Set<string>,
		selected?: ResourceSummary | null,
	) => {
		const entries = buildResourceTableEntries(page, collapsed, selected);
		const next = new Map<string, ResourceTableEntry>();
		let unchanged = entries.length === previousEntries.length;
		for (let index = 0; index < entries.length; index++) {
			const entry = entries[index];
			const key = `${entry.type}:${entry.key}`;
			const old = previous.get(key);
			if (old && sameEntry(old, entry)) entries[index] = old;
			if (entries[index] !== previousEntries[index]) unchanged = false;
			next.set(key, entries[index]);
		}
		previous = next;
		if (!unchanged) previousEntries = entries;
		return previousEntries;
	};
}

function sameEntry(
	left: ResourceTableEntry,
	right: ResourceTableEntry,
): boolean {
	if (left.type === "resource" || right.type === "resource") {
		return (
			left.type === "resource" &&
			right.type === "resource" &&
			left.resource === right.resource
		);
	}
	return (
		left.type === right.type &&
		left.label === right.label &&
		left.count === right.count &&
		left.collapsed === right.collapsed &&
		(left.type !== "type" ||
			(right.type === "type" && left.kind === right.kind))
	);
}
