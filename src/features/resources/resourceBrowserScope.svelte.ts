import type { ArgoResourceFilter } from "@/features/gitops/argo-workspace-model";
import type { ArgoApplicationSummary } from "@/lib/gitops-types";
import { isCustomResourceKind, kindKey, sameKinds } from "@/lib/kind-identity";
import type { NamedView } from "@/lib/named-views";
import type { PathStateResourceBrowserState } from "@/lib/path-state";
import { getSettingsSnapshot } from "@/lib/settings-store";
import type { ResourceKindSelection } from "@/lib/types";
import type { HealthFilter } from "./helpers";
import { initialOwnershipMapOpen, type KindPickerSelection, newlyAvailableKinds } from "./resourceBrowserModel";

interface ScopeOptions {
	initialNamespaces: string[];
	initialKinds: ResourceKindSelection[];
	initialKindSelection: KindPickerSelection | null;
	availableKinds: ResourceKindSelection[];
	initialSearch: string;
	initialGitOpsFilter: string;
	initialHealthFilter: HealthFilter;
	gitOpsFocusApplication: ArgoApplicationSummary | null;
	kindScopeLocked: boolean;
	initialPathState: PathStateResourceBrowserState | null;
	workspaceContexts: readonly string[];
	/** The opened named view. Its scope is explicit: nothing is added to it later. */
	namedView: { view: NamedView; revision: number } | null;
	selectAddedKinds: boolean;
	customResourcesEnabled: boolean;
}

interface BrowserScope extends Omit<PathStateResourceBrowserState, "collapsedGroups"> {
	namespacesEdited: boolean;
	kindMode: "default" | "explicit" | "all";
	collapsedGroups: Set<string>;
	filterSearch: string;
	argoResourceFilter: ArgoResourceFilter;
}

export function resourceBrowserScope(
	options: ScopeOptions,
	scopeReadReady: () => boolean,
	savePathState: (state: PathStateResourceBrowserState) => void,
	safePageIndex: () => number,
) {
	const scope = $state<BrowserScope>({
		selectedNamespaces: [],
		namespacesEdited: false,
		selectedKinds: [],
		kindMode: "default",
		search: "",
		filterSearch: "",
		gitOpsFilter: "",
		healthFilter: "all",
		argoResourceFilter: "none",
		sortColumn: "name",
		sortDesc: false,
		pageIndex: 0,
		scopeEditorOpen: false,
		collapsedGroups: new Set<string>(),
		selectedTopologyNodeId: null,
		topologyMode: "ownership",
		mapPanelOpen: initialOwnershipMapOpen(options.initialPathState, getSettingsSnapshot().showOwnershipMapByDefault),
		tablePanelOpen: true,
		contextFilter: [],
	});
	let appliedScopeKey = $state("");
	let appliedAvailableKinds = $state.raw<ResourceKindSelection[]>([]);
	let initialPathStateConsumed = false;
	let viewApplied = false;

	const incomingScopeKey = $derived(
		JSON.stringify({
			namespaces: [...options.initialNamespaces].sort(),
			kinds: options.initialKinds.map(kindKey).sort(),
			locked: options.kindScopeLocked,
			selectAddedKinds: options.selectAddedKinds,
			search: options.initialSearch,
			gitOpsFilter: options.initialGitOpsFilter,
			healthFilter: options.initialHealthFilter,
			namedView: options.namedView ? `${options.namedView.view.id}:${options.namedView.revision}` : null,
			argoApplication: options.gitOpsFocusApplication
				? `${options.gitOpsFocusApplication.namespace ?? ""}:${options.gitOpsFocusApplication.name}`
				: null,
		}),
	);
	// A pre effect, so the query options and the table see the new scope in the same flush. Applied after
	// the DOM update, the table passed through an empty page, and Svelte 5.58.1+ then kept the old rows.
	$effect.pre(() => {
		if (appliedScopeKey === incomingScopeKey) return;
		const pathState = initialPathStateConsumed || options.kindScopeLocked ? null : options.initialPathState;
		scope.namespacesEdited = false;
		scope.selectedNamespaces = pathState ? [...pathState.selectedNamespaces] : [...options.initialNamespaces];
		// Read picker memory only on navigation. Feeding it into incomingScopeKey
		// would reset the search, sort and panels every time a checkbox changes.
		const selection = options.initialKindSelection;
		const view = options.namedView?.view;
		if (view) {
			scope.kindMode = "explicit";
			scope.selectedKinds = [...(pathState?.selectedKinds ?? view.kinds)];
		} else if (Array.isArray(selection)) {
			scope.kindMode = "explicit";
			scope.selectedKinds = [...selection];
		} else {
			scope.kindMode = selection === "all" ? "all" : "default";
			scope.selectedKinds = pathState?.selectedKinds.length ? [...pathState.selectedKinds] : [...options.initialKinds];
		}
		appliedScopeKey = incomingScopeKey;
		appliedAvailableKinds = options.selectAddedKinds ? options.initialKinds : options.availableKinds;
		// A view keeps a context the workspace lost, so its rows stay empty instead of widening to every context.
		if (view) scope.contextFilter = [...(pathState?.contextFilter ?? view.contexts)];
		else if (pathState) scope.contextFilter = pathState.contextFilter.filter((context) => options.workspaceContexts.includes(context));
		else if (viewApplied) scope.contextFilter = [];
		viewApplied = Boolean(view);
		scope.search = pathState?.search ?? view?.search ?? options.initialSearch;
		scope.filterSearch = scope.search;
		scope.gitOpsFilter = pathState?.gitOpsFilter ?? view?.gitOpsOwner ?? options.initialGitOpsFilter;
		scope.healthFilter = pathState?.healthFilter ?? view?.health ?? options.initialHealthFilter;
		scope.argoResourceFilter = "none";
		scope.sortColumn = pathState?.sortColumn ?? view?.sort.column ?? "name";
		scope.sortDesc = pathState?.sortDesc ?? view?.sort.desc ?? false;
		scope.pageIndex = pathState?.pageIndex ?? 0;
		scope.scopeEditorOpen = pathState?.scopeEditorOpen ?? false;
		scope.collapsedGroups = new Set(pathState?.collapsedGroups ?? []);
		scope.selectedTopologyNodeId = pathState?.selectedTopologyNodeId ?? null;
		scope.topologyMode = pathState?.topologyMode ?? "ownership";
		scope.mapPanelOpen = initialOwnershipMapOpen(pathState, getSettingsSnapshot().showOwnershipMapByDefault);
		scope.tablePanelOpen = pathState?.tablePanelOpen ?? true;
		initialPathStateConsumed = true;
	});
	/** Selects kinds that became available since they were last applied. */
	function selectNewlyAvailableKinds() {
		if (sameKinds(appliedAvailableKinds, options.availableKinds)) return;
		const additions = scope.kindMode === "default" && options.selectAddedKinds
			? newlyAvailableKinds(options.availableKinds, appliedAvailableKinds, scope.selectedKinds)
			: [];
		appliedAvailableKinds = options.availableKinds;
		if (additions.length > 0) scope.selectedKinds = [...scope.selectedKinds, ...additions];
	}
	$effect(() => {
		if (appliedScopeKey !== "") selectNewlyAvailableKinds();
	});

	$effect(() => {
		if (options.kindScopeLocked) {
			if (scope.selectedKinds.length !== options.initialKinds.length ||
				scope.selectedKinds.some((kind, index) => kindKey(kind) !== kindKey(options.initialKinds[index]))) {
				scope.selectedKinds = [...options.initialKinds];
			}
			appliedAvailableKinds = options.availableKinds;
			return;
		}
		if (!options.customResourcesEnabled) {
			const builtinKinds = scope.selectedKinds.filter((kind) => !isCustomResourceKind(kind));
			if (builtinKinds.length !== scope.selectedKinds.length) scope.selectedKinds = builtinKinds;
			appliedAvailableKinds = options.availableKinds;
			return;
		}
		if (appliedScopeKey !== "" && scopeReadReady()) {
			selectNewlyAvailableKinds();
		}
	});
	$effect(() => {
		const value = scope.search;
		const frame = requestAnimationFrame(() => {
			if (scope.filterSearch === value) return;
			scope.filterSearch = value;
			scope.pageIndex = 0;
		});
		return () => cancelAnimationFrame(frame);
	});
	$effect(() => {
		savePathState({
			selectedNamespaces: scope.selectedNamespaces,
			selectedKinds: scope.selectedKinds,
			contextFilter: scope.contextFilter,
			search: scope.search,
			gitOpsFilter: scope.gitOpsFilter,
			healthFilter: scope.healthFilter,
			sortColumn: scope.sortColumn,
			sortDesc: scope.sortDesc,
			pageIndex: safePageIndex(),
			scopeEditorOpen: scope.scopeEditorOpen,
			collapsedGroups: [...scope.collapsedGroups],
			topologyMode: scope.topologyMode,
			selectedTopologyNodeId: scope.selectedTopologyNodeId,
			mapPanelOpen: scope.mapPanelOpen,
			tablePanelOpen: scope.tablePanelOpen,
		});
	});

	return scope;
}
