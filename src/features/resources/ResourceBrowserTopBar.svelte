<script lang="ts">
	import type { Snippet } from "svelte";
	import { Bookmark, Search, SlidersHorizontal, X } from "lucide-svelte";
	import {
		Badge,
		Button,
		InputGroup,
		InputGroupAddon,
		InputGroupInput,
		InputGroupText,
		Select,
		SelectContent,
		SelectGroup,
		SelectItem,
		SelectTrigger,
		SelectValue,
	} from "@/components/ui/svelte";
	import type {
		ArgoResourceCounts,
		ArgoResourceFilter,
	} from "@/features/gitops/argo-workspace-model";
	import type { GitOpsOwnershipFilter } from "@/lib/gitops-ownership-evidence";
	import type { MetricsCard } from "@/lib/resource-metrics";
	import type { NamespaceSummary, ResourceKindSelection } from "@/lib/types";
	import HealthSummaryStrip from "./HealthSummaryStrip.svelte";
	import type { HealthFilter, HealthSummary } from "./helpers";
	import ResourceQueryControls from "./ResourceQueryControls.svelte";
	import ResourceQueryStatus from "./ResourceQueryStatus.svelte";
	import type { ResourceQuery } from "./resourceQuery";
	import ResourceScopeSelector from "./ResourceScopeSelector.svelte";
	import { kindKey, kindLabel } from "@/lib/kind-identity";

	let {
		selectedNamespaces,
		selectedKinds,
		kindScopeLocked = false,
		onBackToKinds,
		namespaceOptions,
		kindOptions,
		selectedNamespaceSet,
		selectedKindSet,
		healthSummary,
		healthFilter,
		argoSummary = null,
		argoFilter = "none",
		hideHistoricalReplicaSets = false,
		search = $bindable(""),
		query,
		queryHints,
		onManageViews,
		gitOpsFilter,
		gitOpsFilters,
		metricsCard,
		contexts = [],
		contextFilter = [],
		onContextFilterChange = () => {},
		customResourcesStatus,
		refreshControls,
		onAllNamespacesSelect,
		onAllKindsSelect,
		onNamespaceToggle,
		onKindToggle,
		onHealthSelect,
		onArgoFilterSelect = () => {},
		onHideHistoricalReplicaSetsChange = () => {},
		onGitOpsFilterChange,
		onClearFilters,
	}: {
		selectedNamespaces: string[];
		selectedKinds: ResourceKindSelection[];
		kindScopeLocked?: boolean;
		onBackToKinds: () => void;
		namespaceOptions: NamespaceSummary[];
		kindOptions: ResourceKindSelection[];
		selectedNamespaceSet: Set<string>;
		selectedKindSet: Set<string>;
		healthSummary: HealthSummary;
		healthFilter: HealthFilter;
		argoSummary?: ArgoResourceCounts | null;
		argoFilter?: ArgoResourceFilter;
		hideHistoricalReplicaSets?: boolean;
		search?: string;
		query: ResourceQuery;
		/** Filters that name something outside the scope that was read. */
		queryHints: readonly string[];
		onManageViews?: () => void;
		gitOpsFilter: string;
		gitOpsFilters: GitOpsOwnershipFilter[];
		metricsCard: MetricsCard;
		/** The contexts read, in rank order. The Context filter shows only for more than one. */
		contexts?: readonly string[];
		/** Contexts whose rows show; empty shows every context. */
		contextFilter?: string[];
		onContextFilterChange?: (contexts: string[]) => void;
		customResourcesStatus?: string | null;
		refreshControls: Snippet;
		onAllNamespacesSelect: () => void;
		onAllKindsSelect: () => void;
		onNamespaceToggle: (namespace: string, checked: boolean) => void;
		onKindToggle: (kind: ResourceKindSelection, checked: boolean) => void;
		onHealthSelect: (filter: HealthFilter) => void;
		onArgoFilterSelect?: (filter: ArgoResourceFilter) => void;
		onHideHistoricalReplicaSetsChange?: (hide: boolean) => void;
		onGitOpsFilterChange: (value: string) => void;
		onClearFilters: () => void;
	} = $props();

	let filtersOpen = $state(false);
	const id = $props.id();
	const queryErrorId = `${id}-query-error`;
	const searchId = `${id}-search`;
	const extraCount = $derived(Number(argoFilter !== "none") + Number(hideHistoricalReplicaSets));
	const contextNarrowed = $derived(contextFilter.length > 0 && contexts.some((context) => !contextFilter.includes(context)));
	const hasFilters = $derived(Boolean(search || gitOpsFilter || healthFilter !== "all" || argoFilter !== "none" || contextNarrowed));
	const contextScopeOptions = $derived(contexts.map((context) => ({ key: context, label: context })));
	// Rank order is kept; selecting every context, or none, clears the filter.
	function toggleContext(context: string, checked: boolean) {
		const shown = contextFilter.length === 0 ? contexts : contextFilter;
		const next = contexts.filter((candidate) => candidate === context ? checked : shown.includes(candidate));
		onContextFilterChange(next.length === contexts.length ? [] : next);
	}
	const namespaceLabel = $derived(
		selectedNamespaces.length === 0
			? "All"
			: selectedNamespaces.length <= 2
				? selectedNamespaces.join(", ")
				: `${selectedNamespaces.slice(0, 2).join(", ")} +${selectedNamespaces.length - 2}`,
	);
	const kindsLabel = $derived(
		selectedKinds.length === 0
			? "None"
			: selectedKinds.length <= 3
				? selectedKinds.map(kindLabel).join(", ")
				: `${selectedKinds.slice(0, 3).map(kindLabel).join(", ")} +${selectedKinds.length - 3}`,
	);
	const namespaceScopeOptions = $derived(
		namespaceOptions.map((namespace) => ({ key: namespace.name, label: namespace.name })),
	);
	const kindScopeOptions = $derived(
		kindOptions.map((kind) => ({
			key: kindKey(kind),
			label: kindLabel(kind),
		})),
	);
	const allKindsSelected = $derived(
		kindOptions.length > 0 &&
		kindOptions.every((kind) => selectedKindSet.has(kindKey(kind))),
	);

	function argoButtonClass(active: boolean) {
		return [
			"h-7 gap-1.5 bg-background/30 px-2 text-[0.6875rem] font-normal hover:bg-background/50",
			active ? "border-primary/50 bg-primary/10" : "",
		].join(" ");
	}

</script>

{#snippet ArgoFilterButton(filter: ArgoResourceFilter, label: string, count: number, dotClass: string)}
	<Button type="button" variant="outline" size="sm" class={argoButtonClass(argoFilter === filter)} aria-pressed={argoFilter === filter} onclick={() => onArgoFilterSelect(filter)}><span class={`size-1.5 rounded-full ${dotClass}`}></span><span>{label}</span><strong class="tabular-nums">{count}</strong></Button>
{/snippet}

<section class="@container rounded-lg border shrink-0 bg-surface-1 p-3 shadow-sm" aria-label="Resource controls">
	<div class="flex flex-wrap items-center gap-2">
		<div class="flex min-w-0 flex-wrap items-center gap-2" aria-label="Current resource scope">
			<ResourceScopeSelector
				triggerLabel="Namespace"
				triggerValue={namespaceLabel}
				triggerAriaLabel="Edit namespace scope"
				heading="Namespaces"
				selectAllLabel="Select all namespaces"
				searchAriaLabel="Search namespaces"
				searchPlaceholder="Search namespaces..."
				emptyLabel="No namespaces found"
				noMatchesLabel="No matching namespaces"
				options={namespaceScopeOptions}
				selectedKeys={selectedNamespaceSet}
				allSelected={selectedNamespaces.length === 0}
				onSelectAll={onAllNamespacesSelect}
				onToggle={onNamespaceToggle}
			/>

			{#if contexts.length > 1}
				<ResourceScopeSelector
					triggerLabel="Context"
					triggerValue={!contextNarrowed ? "All" : contextFilter.join(", ")}
					triggerAriaLabel="Edit context filter"
					heading="Contexts"
					selectAllLabel="Select all contexts"
					searchAriaLabel="Search contexts"
					searchPlaceholder="Search contexts..."
					emptyLabel="No contexts"
					noMatchesLabel="No matching contexts"
					options={contextScopeOptions}
					selectedKeys={new Set(contextFilter)}
					allSelected={!contextNarrowed}
					onSelectAll={() => onContextFilterChange([])}
					onToggle={toggleContext}
				/>
			{/if}

			{#if kindScopeLocked}
				<Badge variant="outline">Kind {kindsLabel}</Badge>
				<Button type="button" variant="outline" size="sm" onclick={onBackToKinds}>Back to kinds</Button>
			{:else}
				<ResourceScopeSelector
					triggerLabel="Kinds"
					triggerValue={kindsLabel}
					triggerAriaLabel="Edit resource kinds"
					heading="Kinds"
					selectAllLabel="Select all kinds"
					searchAriaLabel="Search resource kinds"
					searchPlaceholder="Search kinds..."
					emptyLabel="No kinds found"
					noMatchesLabel="No matching kinds"
					options={kindScopeOptions}
					selectedKeys={selectedKindSet}
					allSelected={allKindsSelected}
					onSelectAll={onAllKindsSelect}
					onToggle={(key, checked) => {
						const kind = kindOptions.find((option) => kindKey(option) === key);
						if (kind) onKindToggle(kind, checked);
					}}
				/>
			{/if}
		</div>

		<InputGroup class="h-[var(--kc-field)] min-w-0 flex-[1_1_9rem] border bg-surface-2">
			<InputGroupAddon align="inline-start">
				<InputGroupText><Search class="size-4" /></InputGroupText>
			</InputGroupAddon>
			<InputGroupInput
				id={searchId}
				aria-label="Search resources"
				class="h-7 text-xs"
				bind:value={search}
				placeholder="Search resources..."
				aria-invalid={query.error ? "true" : undefined}
				aria-describedby={query.error ? queryErrorId : undefined}
			/>
		</InputGroup>

		<div class="flex min-w-0 flex-wrap items-center gap-2 empty:hidden">
			{#if gitOpsFilters.length > 0}
				<Select
					value={gitOpsFilter || "__all"}
					items={[
						{ value: "__all", label: "All GitOps owners" },
						...gitOpsFilters.map((filter) => ({
							value: filter.key,
							label: filter.label,
						})),
					]}
					onValueChange={onGitOpsFilterChange}
				>
					<SelectTrigger class="h-[var(--kc-field)] max-w-56 border bg-surface-2">
						<SelectValue placeholder="All GitOps owners" />
					</SelectTrigger>
					<SelectContent>
						<SelectGroup>
							<SelectItem value="__all">All GitOps owners</SelectItem>
							{#each gitOpsFilters as filter (filter.key)}
								<SelectItem value={filter.key}>{filter.label}</SelectItem>
							{/each}
						</SelectGroup>
					</SelectContent>
				</Select>
			{/if}
		</div>
		<Button type="button" size="sm" variant="outline" class="h-[var(--kc-control)]" aria-label="Filters" aria-description={extraCount ? `Active filters: ${extraCount}` : undefined} aria-expanded={filtersOpen} onclick={() => (filtersOpen = !filtersOpen)}>
			<SlidersHorizontal data-icon="inline-start" /> Filters
			{#if extraCount}<span class="text-primary">{extraCount}</span>{/if}
		</Button>
		{#if hasFilters}
			<Button variant="outline" size="sm" class="h-[var(--kc-field)] bg-surface-2" onclick={onClearFilters}>
				<X data-icon="inline-start" />
				Clear
			</Button>
		{/if}
		{#if onManageViews}
			<Button type="button" size="sm" variant="outline" class="h-[var(--kc-control)]" aria-label="Named views" onclick={onManageViews}>
				<Bookmark data-icon="inline-start" /> Views
			</Button>
		{/if}
		{@render refreshControls()}
	</div>
	<ResourceQueryStatus {query} hints={queryHints} errorId={queryErrorId} {searchId} bind:search />

	<HealthSummaryStrip summary={healthSummary} selected={healthFilter} onSelect={onHealthSelect} />

	{#if filtersOpen}
		<div class="mt-2 flex min-w-0 flex-wrap items-center gap-x-4 gap-y-1 border-t pt-1.5">
			<div role="group" aria-label="Resource metrics" class="min-w-0 text-[0.6875rem] leading-4">
				<div class="font-semibold text-foreground">Resource metrics</div>
				<div class="text-muted-foreground">{metricsCard.message}</div>
				{#if metricsCard.contexts.length > 0}
					<ul class="text-muted-foreground">
						{#each metricsCard.contexts as line (line)}<li>{line}</li>{/each}
					</ul>
				{/if}
			</div>

			<div class="min-w-0 text-[0.6875rem] leading-4">
				<div class="font-semibold text-foreground">Custom Resources</div>
				<div class="text-muted-foreground">{customResourcesStatus ?? "available"}</div>
			</div>

			<label class="flex items-center gap-1.5 text-[0.6875rem] text-muted-foreground">
				<input
					type="checkbox"
					checked={hideHistoricalReplicaSets}
					onchange={(event) => onHideHistoricalReplicaSetsChange(event.currentTarget.checked)}
				/>
				Hide historical ReplicaSets
			</label>
			<ResourceQueryControls {query} bind:search />
		</div>
	{/if}

	{#if filtersOpen && argoSummary}
		<div class="mt-2 flex min-w-0 flex-wrap items-center gap-2 border-t pt-2" aria-label="Argo CD resource filters">
			<div class="mr-1 flex items-center gap-1.5 text-[0.625rem] font-semibold uppercase tracking-wide text-muted-foreground"><span class="size-1.5 rounded-full bg-sky-400"></span>Argo CD resources</div>
			{@render ArgoFilterButton("allManaged", "All managed", argoSummary.total, "bg-muted-foreground")}
			{@render ArgoFilterButton("needsSync", "Needs sync", argoSummary.needsSync, "bg-amber-400")}
			{@render ArgoFilterButton("healthy", "Healthy", argoSummary.healthy, "bg-emerald-400")}
			{@render ArgoFilterButton("degraded", "Degraded", argoSummary.degraded, "bg-red-400")}
			{@render ArgoFilterButton("progressing", "Progressing", argoSummary.progressing, "bg-amber-400")}
			{@render ArgoFilterButton("prune", "Prune", argoSummary.prune, "bg-red-400")}
		</div>
	{/if}

</section>
