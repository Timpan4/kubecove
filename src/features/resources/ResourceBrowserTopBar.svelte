<script lang="ts">
	import type { Snippet } from "svelte";
	import { ChevronDown, ChevronUp, GitBranch, Search, X } from "lucide-svelte";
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
	import type { HealthFilter, HealthSummary } from "./helpers";
	import ResourceScopeSelector from "./ResourceScopeSelector.svelte";
	import { kindKey, kindLabel } from "@/lib/kind-identity";

	let {
		selectedNamespaces,
		selectedKinds,
		kindScopeLocked = false,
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
		gitOpsFilter,
		gitOpsFilters,
		metricsCard,
		contexts = [],
		contextFilter = [],
		onContextFilterChange = () => {},
		customResourcesStatus,
		summaryOpen = true,
		mapPanelOpen = false,
		onSummaryToggle = () => {},
		onMapToggle = () => {},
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
		gitOpsFilter: string;
		gitOpsFilters: GitOpsOwnershipFilter[];
		metricsCard: MetricsCard;
		/** Workspace contexts in rank order. The Context filter shows only for more than one. */
		contexts?: readonly string[];
		/** Contexts whose rows show; empty shows every context. */
		contextFilter?: string[];
		onContextFilterChange?: (contexts: string[]) => void;
		customResourcesStatus?: string | null;
		summaryOpen?: boolean;
		mapPanelOpen?: boolean;
		onSummaryToggle?: () => void;
		onMapToggle?: () => void;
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

	const hasFilters = $derived(Boolean(search || gitOpsFilter || healthFilter !== "all" || argoFilter !== "none" || contextFilter.length));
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

	function healthButtonClass(active: boolean) {
		return [
			"h-auto min-h-12 w-full flex-col items-start justify-center gap-0.5 bg-background/30 px-2.5 py-1.5 text-left font-normal hover:bg-background/50",
			active ? "border-primary/50 bg-primary/10" : "",
		].join(" ");
	}

	function argoButtonClass(active: boolean) {
		return [
			"h-7 gap-1.5 bg-background/30 px-2 text-[0.6875rem] font-normal hover:bg-background/50",
			active ? "border-primary/50 bg-primary/10" : "",
		].join(" ");
	}

	function countClass(value: number, tone?: "success" | "warning" | "danger" | "info") {
		if (value === 0) return "text-muted-foreground/70";
		if (tone === "success") return "text-emerald-300";
		if (tone === "warning") return "text-amber-300";
		if (tone === "danger") return "text-red-300";
		if (tone === "info") return "text-sky-300";
		return "text-foreground";
	}
</script>

{#snippet ArgoFilterButton(filter: ArgoResourceFilter, label: string, count: number, dotClass: string)}
	<Button type="button" variant="outline" size="sm" class={argoButtonClass(argoFilter === filter)} aria-pressed={argoFilter === filter} onclick={() => onArgoFilterSelect(filter)}><span class={`size-1.5 rounded-full ${dotClass}`}></span><span>{label}</span><strong class="tabular-nums">{count}</strong></Button>
{/snippet}

<section class="@container rounded-lg border bg-surface-1 p-2 shadow-sm" aria-label="Resource controls">
	<div class="grid gap-2 @5xl:grid-cols-[auto_minmax(18rem,1fr)_auto] @5xl:items-center">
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
					triggerValue={contextFilter.length === 0 ? "All" : contextFilter.join(", ")}
					triggerAriaLabel="Edit context filter"
					heading="Contexts"
					selectAllLabel="Select all contexts"
					searchAriaLabel="Search contexts"
					searchPlaceholder="Search contexts..."
					emptyLabel="No contexts"
					noMatchesLabel="No matching contexts"
					options={contextScopeOptions}
					selectedKeys={new Set(contextFilter)}
					allSelected={contextFilter.length === 0}
					onSelectAll={() => onContextFilterChange([])}
					onToggle={toggleContext}
				/>
			{/if}

			{#if kindScopeLocked}
				<Badge variant="outline">Kind {kindsLabel}</Badge>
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

		<InputGroup class="h-8 min-w-0 border bg-background/70">
			<InputGroupAddon align="inline-start">
				<InputGroupText><Search class="size-4" /></InputGroupText>
			</InputGroupAddon>
			<InputGroupInput
				aria-label="Search resources"
				class="h-7 text-xs"
				bind:value={search}
				placeholder="Search by name, namespace, kind, owner, GitOps owner, Helm release..."
			/>
		</InputGroup>

		<div class="flex min-w-0 flex-wrap items-center gap-2 @5xl:justify-end">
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
					<SelectTrigger class="h-8 max-w-56 border bg-background/70">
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
			<Button
				type="button"
				variant="outline"
				size="sm"
				class={`h-8 gap-1.5 bg-background/70 px-2.5 text-xs ${summaryOpen ? "border-primary/40 bg-primary/10 text-foreground" : "text-muted-foreground"}`}
				aria-pressed={summaryOpen}
				aria-label="Toggle resource summary"
				onclick={onSummaryToggle}
			>
				{#if summaryOpen}
					<ChevronUp class="size-3.5" aria-hidden="true" />
				{:else}
					<ChevronDown class="size-3.5" aria-hidden="true" />
				{/if}
				<span>Summary</span>
			</Button>
			<Button
				type="button"
				variant="outline"
				size="sm"
				class={`h-8 gap-1.5 bg-background/70 px-2.5 text-xs ${mapPanelOpen ? "border-primary/40 bg-primary/10 text-foreground" : "text-muted-foreground"}`}
				aria-pressed={mapPanelOpen}
				aria-label="Toggle ownership map"
				onclick={onMapToggle}
			>
				<GitBranch class="size-3.5" aria-hidden="true" />
				<span>Map</span>
			</Button>
			{#if !summaryOpen}
				{@render refreshControls()}
			{/if}
			{#if hasFilters}
				<Button variant="outline" size="sm" class="h-8 bg-background/70" onclick={onClearFilters}>
					<X data-icon="inline-start" />
					Clear
				</Button>
			{/if}
		</div>
	</div>

	{#if summaryOpen}
		<div class="mt-2 grid gap-2 border-t pt-2 @5xl:grid-cols-2 @5xl:items-stretch">
		<div class="grid grid-cols-2 gap-2 @3xl:grid-cols-4 @7xl:grid-cols-7" aria-label="Resource health summary">
			<Button
				type="button"
				variant="outline"
				class={healthButtonClass(healthFilter === "all")}
				aria-pressed={healthFilter === "all"}
				onclick={() => onHealthSelect("all")}
			>
				<span class="text-[0.625rem] font-semibold uppercase text-muted-foreground">Total</span>
				<strong class={`tabular-nums ${countClass(healthSummary.total)}`}>{healthSummary.total}</strong>
			</Button>
			<Button
				type="button"
				variant="outline"
				class={healthButtonClass(healthFilter === "healthy")}
				aria-pressed={healthFilter === "healthy"}
				onclick={() => onHealthSelect("healthy")}
			>
				<span class="text-[0.625rem] font-semibold uppercase text-muted-foreground">Healthy</span>
				<strong class={`tabular-nums ${countClass(healthSummary.healthy, "success")}`}>
					{healthSummary.healthy}
				</strong>
			</Button>
			<Button
				type="button"
				variant="outline"
				class={healthButtonClass(healthFilter === "unknown")}
				aria-pressed={healthFilter === "unknown"}
				onclick={() => onHealthSelect("unknown")}
			>
				<span class="text-[0.625rem] font-semibold uppercase text-muted-foreground">Unknown</span>
				<strong class={`tabular-nums ${countClass(healthSummary.unknown)}`}>
					{healthSummary.unknown}
				</strong>
			</Button>
			<Button
				type="button"
				variant="outline"
				class={healthButtonClass(healthFilter === "notEvaluated")}
				aria-pressed={healthFilter === "notEvaluated"}
				onclick={() => onHealthSelect("notEvaluated")}
			>
				<span class="text-[0.625rem] font-semibold uppercase text-muted-foreground">Not evaluated</span>
				<strong class={`tabular-nums ${countClass(healthSummary.notEvaluated)}`}>
					{healthSummary.notEvaluated}
				</strong>
			</Button>
			<Button
				type="button"
				variant="outline"
				class={healthButtonClass(healthFilter === "attention")}
				aria-pressed={healthFilter === "attention"}
				onclick={() => onHealthSelect("attention")}
			>
				<span class="text-[0.625rem] font-semibold uppercase text-muted-foreground">Needs attention</span>
				<strong class={`tabular-nums ${countClass(healthSummary.attention, "warning")}`}>
					{healthSummary.attention}
				</strong>
			</Button>
			<Button
				type="button"
				variant="outline"
				class={healthButtonClass(healthFilter === "degraded")}
				aria-pressed={healthFilter === "degraded"}
				onclick={() => onHealthSelect("degraded")}
			>
				<span class="text-[0.625rem] font-semibold uppercase text-muted-foreground">Degraded</span>
				<strong class={`tabular-nums ${countClass(healthSummary.degraded, "danger")}`}>
					{healthSummary.degraded}
				</strong>
			</Button>
			<Button
				type="button"
				variant="outline"
				class={healthButtonClass(healthFilter === "restarted")}
				aria-pressed={healthFilter === "restarted"}
				onclick={() => onHealthSelect("restarted")}
			>
				<span class="text-[0.625rem] font-semibold uppercase text-muted-foreground">Restart evidence</span>
				<strong class={`tabular-nums ${countClass(healthSummary.restartEvidence, "info")}`}>
					{healthSummary.restartEvidence}
				</strong>
			</Button>
		</div>

		<div class="grid min-w-0 gap-2 @3xl:grid-cols-[minmax(0,1fr)_minmax(0,1fr)] @5xl:grid-cols-[minmax(12rem,1fr)_minmax(12rem,1fr)] @7xl:grid-cols-[minmax(12rem,1fr)_minmax(12rem,1fr)_minmax(12rem,auto)]">
			<div role="group" aria-label="Resource metrics" class="rounded-md border bg-background/30 px-3 py-2 text-xs">
				<div class="font-semibold text-foreground">Resource metrics</div>
				<div class="text-muted-foreground">{metricsCard.message}</div>
				{#if metricsCard.contexts.length > 0}
					<ul class="text-muted-foreground">
						{#each metricsCard.contexts as line (line)}<li>{line}</li>{/each}
					</ul>
				{/if}
			</div>

			<div class="rounded-md border bg-background/30 px-3 py-2 text-xs">
				<div class="font-semibold text-foreground">Custom Resources</div>
				<div class="text-muted-foreground">{customResourcesStatus ?? "available"}</div>
			</div>

			<div class="flex items-center justify-end">{@render refreshControls()}</div>
		</div>
		</div>
	{/if}

	{#if argoSummary}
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

	{#if summaryOpen}
		<label class="mt-2 flex w-fit items-center gap-2 border-t pt-2 text-xs text-muted-foreground">
			<input
				type="checkbox"
				checked={hideHistoricalReplicaSets}
				onchange={(event) => onHideHistoricalReplicaSetsChange(event.currentTarget.checked)}
			/>
			Hide historical ReplicaSets
		</label>
	{/if}
</section>
