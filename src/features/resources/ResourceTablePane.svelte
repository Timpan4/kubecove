<script lang="ts">
	import { untrack } from "svelte";
	import { ArrowDown, ArrowUp, ChevronDown, ChevronRight, ChevronsUpDown, PanelRightClose, PanelRightOpen, Pin, Table2, X } from "lucide-svelte";
	import { Badge, Button, Checkbox, Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@/components/ui/svelte";
	import { getResourceGroupVisual, getResourceKindVisual } from "@/app/svelte/resourceVisuals";
	import CopyableText from "@/components/CopyableText.svelte";
	import TimestampText from "@/components/TimestampText.svelte";
	import { STATUS_BADGE_STYLES } from "@/components/status-badge-styles";
	import type { ChipVariant } from "@/features/argo/status";
	import { gitOpsOwnership } from "@/lib/gitops-ownership-evidence";
	import { declaredColumnsNote, declaredTableColumns, printerCell, printerCellTitle, printerColumnLabel, printerSortColumn } from "@/lib/printer-columns";
	import { resourceKey } from "@/lib/resource-identity";
	import { formatCpuMillicores, formatMemoryBytes, resourceMetricFor, type ResourceMetricIndex } from "@/lib/resource-metrics";
	import type { TauriClient } from "@/lib/tauri";
	import type { ResourceSummary } from "@/lib/types";
	import { cnfast } from "@/lib/utils";
	import { EMPTY_PAGE_CLASS, ROW_CLASS, SELECTED_ROW_CLASS, STICKY_APP_GROUP_TOP, STICKY_TYPE_GROUP_TOP, TABLE_CLASS } from "./constants";
	import { resourceReadyChip } from "./helpers";
	import { CPU_USAGE_DESCRIPTION, MEMORY_USAGE_DESCRIPTION, READINESS_NOT_REPORTED, RESTART_COUNT_NOT_REPORTED } from "./operational-data";
	import type { ResourceGrouping } from "@/lib/settings";
	import type { ResourceSort, ResourceSortColumn, ResourceTableModel, ResourceTablePage } from "./resourceTableTypes";
	import { currentSelection, type ResourceSelection, selectionKey, selectionRange, setSelected } from "./resource-selection";
	import ResourceBulkBar from "./ResourceBulkBar.svelte";
	import ResourceSelectCell from "./ResourceSelectCell.svelte";
	import ResourceTableStatus from "./ResourceTableStatus.svelte";
	import { focusWasLost, tableReturns } from "./table-return";

	let {
		tableModel, setGrouping, revealSelectedPage, tablePanelOpen = $bindable(), tableHeadingElement = $bindable(),
		pageIndex = $bindable(), sort, onSortChange,
		collapsedGroups = $bindable(), selectedResource, metricsIndex, contexts, title,
		pinnedResourceKeys, updatesCurrent, selectResource, onResourcePinToggle, client, kubeconfigSourceKey, scopeKey, scopeRows, group = null, onGroupClear,
	}: {
		setGrouping: (grouping: ResourceGrouping) => void;
		revealSelectedPage: () => void;
		tableModel: ResourceTablePage & Pick<ResourceTableModel, "entries">;
		tablePanelOpen: boolean;
		tableHeadingElement: HTMLHeadingElement | undefined;
		pageIndex: number;
		sort: ResourceSort;
		onSortChange: (sort: ResourceSort) => void;
		collapsedGroups: Set<string>;
		selectedResource: ResourceSummary | null;
		metricsIndex: ResourceMetricIndex;
		contexts: readonly string[];
		title: string;
		pinnedResourceKeys: readonly string[];
		updatesCurrent: boolean;
		selectResource: (resource: ResourceSummary) => void;
		onResourcePinToggle: (resource: ResourceSummary) => void;
		client: TauriClient;
		kubeconfigSourceKey?: string;
		/** What the rows are read for. Another scope clears the picked rows. */
		scopeKey: string;
		/** Every row of the scope, before search and filters. */
		scopeRows: readonly ResourceSummary[];
		/** The map group the rows are limited to. */
		group?: { label: string } | null;
		onGroupClear?: () => void;
	} = $props();

	const groupings = [
		["owner", "Owner"],
		["ownerKind", "Owner + kind"],
		["flat", "Flat"],
	] as const;
	const EMPTY_CELL = "—";
	const multiContext = $derived(tableModel.multiContext);
	const pinnedResourceKeySet = $derived(new Set(pinnedResourceKeys));
	let tableViewportElement = $state<HTMLDivElement | null>(null);
	const pageMetrics = $derived(tableModel.pageRows.map((row) => resourceMetricFor(metricsIndex, row, row.metrics)));
	const cpuVisible = $derived(pageMetrics.some((metric) => metric?.cpuMillicores !== undefined));
	const memoryVisible = $derived(pageMetrics.some((metric) => metric?.memoryBytes !== undefined));
	let tableWidth = $state(0);
	// In the split view these values already appear in the pinned group rows.
	const groupedLabels = $derived(tableWidth < 1100 && tableModel.groupedByGitOps && tableModel.grouping === "ownerKind");
	const showKind = $derived(!groupedLabels || sort.id === "kind");
	const showOwner = $derived(tableModel.columnVisibility.gitOps && !groupedLabels);
	const declared = $derived(declaredTableColumns(tableModel.filteredRows));
	const declaredWidth = (type: string) => (type === "string" ? 140 : 90);
	const tableVisibleColumnCount = $derived(
		6 + Number(showKind) + Number(multiContext) +
			Number(tableModel.columnVisibility.ready) +
			Number(tableModel.columnVisibility.restarts) +
			Number(cpuVisible) +
			Number(memoryVisible) +
			Number(showOwner) +
			declared.items.length,
	);
	const tableMinWidth = $derived(
		286 +
			130 + (multiContext ? 130 : 0) +
			105 +
			(showKind ? 100 : 0) +
			(tableModel.columnVisibility.ready ? 70 : 0) +
			(tableModel.columnVisibility.restarts ? 75 : 0) +
			(cpuVisible ? 65 : 0) +
			(memoryVisible ? 85 : 0) +
			(showOwner ? 110 : 0) +
			declared.items.reduce((width, column) => width + declaredWidth(column.type), 0) +
			65 +
			40,
	);
	const tableStickyMeasureKey = $derived(
		`${tablePanelOpen}:${tableModel.entries.length}:${tableVisibleColumnCount}`,
	);
	const selectedPageRow = $derived(
		selectedResource
			? tableModel.rowForResource(selectedResource)
			: undefined,
	);
	let selection = $state.raw<ResourceSelection>(new Map());
	/** The row that a range starts at. */
	let anchor: string | null = null;
	const shownRows = $derived(tableModel.entries.flatMap((entry) => (entry.type === "resource" ? [entry.resource] : [])));
	const selectableRows = $derived(shownRows.filter((row) => row.uid));
	const isPicked = (row: ResourceSummary) => selection.has(selectionKey(row) ?? "");
	const pickedRows = $derived(selection.size ? selectableRows.filter(isPicked).length : 0);
	function clearSelection() {
		selection = new Map();
		anchor = null;
	}
	function pick(row: ResourceSummary, selected: boolean, range: boolean) {
		selection = setSelected(selection, range ? selectionRange(shownRows, anchor, row) : [row], selected);
		anchor = selectionKey(row);
	}
	$effect.pre(() => {
		if (scopeKey) untrack(clearSelection);
	});
	// An object that is gone, or that another one replaced, leaves the selection.
	$effect.pre(() => {
		const rows = scopeRows;
		untrack(() => (selection = currentSelection(selection, rows)));
	});

	// A watch update can move the selected row without a request to jump back.
	let groupToggle = $state(0);
	const selectedResourceKey = $derived(
		selectedResource ? `${resourceKey(selectedResource)}:${tableModel.grouping}:${sort.id}:${sort.desc}:${pageIndex}:${groupToggle}` : "",
	);
	$effect(() => {
		const measureKey = tableStickyMeasureKey;
		const viewport = tableViewportElement;
		if (!tablePanelOpen || !viewport || !measureKey) return;
		const measure = () => measureTableStickyOffsets(viewport);
		const frame = window.requestAnimationFrame(measure);
		const resizeObserver = "ResizeObserver" in globalThis
			? new ResizeObserver(measure)
			: null;
		resizeObserver?.observe(viewport);
		return () => {
			window.cancelAnimationFrame(frame);
			resizeObserver?.disconnect();
		};
	});

	$effect(() => {
		const viewport = tableViewportElement;
		if (!selectedResourceKey || !tablePanelOpen || !viewport) return;
		let secondFrame: number | null = null;
		const firstFrame = window.requestAnimationFrame(() => {
			scrollSelectedTableRowIntoView(viewport);
			secondFrame = window.requestAnimationFrame(() => scrollSelectedTableRowIntoView(viewport));
		});
		return () => {
			window.cancelAnimationFrame(firstFrame);
			if (secondFrame !== null) window.cancelAnimationFrame(secondFrame);
		};
	});

	const returns = tableReturns();
	/** The row whose details closed last, marked so the reader finds it again. */
	let lastOpenedKey = $state<string | null>(null);
	let detailWasOpen = false;
	function openRow(row: ResourceSummary) {
		returns.open(
			{ key: resourceKey(row), page: tableModel.safePageIndex, scrollTop: tableViewportElement?.scrollTop ?? 0 },
			selectedResource !== null,
		);
		selectResource(row);
	}
	$effect(() => {
		const viewport = tableViewportElement;
		if (selectedResource) {
			detailWasOpen = true;
			returns.shown(resourceKey(selectedResource));
			lastOpenedKey = null;
			return;
		}
		if (!detailWasOpen) return;
		detailWasOpen = false;
		const target = returns.closed();
		if (!target || !viewport) return;
		lastOpenedKey = target.key;
		// The table gets its full size back over two frames, as it does when a row opens.
		let secondFrame: number | null = null;
		const restore = () => {
			const row = viewport.querySelector<HTMLElement>("tr[data-resource-returned]");
			// The scroll position belongs to the page that has the row.
			if (!row) return;
			viewport.scrollTop = target.scrollTop;
			scrollTableRowIntoView(viewport, row);
			if (focusWasLost(document.activeElement)) row.querySelector<HTMLElement>("td:not([data-row-select]) button")?.focus({ preventScroll: true });
		};
		const firstFrame = window.requestAnimationFrame(() => {
			restore();
			secondFrame = window.requestAnimationFrame(restore);
		});
		return () => {
			window.cancelAnimationFrame(firstFrame);
			if (secondFrame !== null) window.cancelAnimationFrame(secondFrame);
		};
	});

	function toggleSort(column: ResourceSortColumn) {
		onSortChange({ id: column, desc: sort.id === column && !sort.desc });
		revealSelectedPage();
	}

	function toggleGroup(key: string) {
		const next = new Set(collapsedGroups);
		if (next.has(key)) next.delete(key);
		else next.add(key);
		collapsedGroups = next;
		groupToggle++;
	}

	function scrollSelectedTableRowIntoView(viewport: HTMLDivElement) {
		const selectedRow = viewport.querySelector<HTMLElement>(
			"tr[data-resource-selected='true']",
		);
		if (selectedRow) scrollTableRowIntoView(viewport, selectedRow);
	}

	function scrollTableRowIntoView(viewport: HTMLDivElement, selectedRow: HTMLElement) {
		const row = selectedRow.getBoundingClientRect();
		const top = viewport.getBoundingClientRect().top;
		const bottom = top + viewport.clientHeight;
		let visibleTop = top;
		for (const cell of viewport.querySelectorAll("thead th:first-child, [data-sticky]")) {
			if (!(cell.compareDocumentPosition(selectedRow) & Node.DOCUMENT_POSITION_FOLLOWING)) continue;
			const bounds = cell.getBoundingClientRect();
			if (bounds.top <= visibleTop + 1 && bounds.bottom > visibleTop) visibleTop = bounds.bottom;
		}
		if (row.top < visibleTop || row.bottom > bottom) {
			viewport.scrollTop += row.top < visibleTop ? row.top - visibleTop : row.bottom - bottom;
		}
	}

	function measureTableStickyOffsets(viewport: HTMLDivElement) {
		const headerRow = viewport.querySelector("thead tr");
		const appGroupCell = viewport.querySelector('[data-sticky="app-group"]');
		const headerHeight = headerRow ? Math.round(headerRow.getBoundingClientRect().height) : 0;
		const appGroupHeight = appGroupCell
			? Math.round(appGroupCell.getBoundingClientRect().height)
			: 0;
		viewport.style.setProperty("--sticky-app-top", `${headerHeight}px`);
		viewport.style.setProperty(
			"--sticky-type-top",
			`${headerHeight + appGroupHeight}px`,
		);
	}

	function statusBadgeVariant(tone: ChipVariant) {
		return STATUS_BADGE_STYLES[tone].variant;
	}

	function statusBadgeClass(tone: ChipVariant) {
		return `rounded-full px-2 py-0 text-[0.6875rem] shadow-none ${STATUS_BADGE_STYLES[tone].className}`;
	}
</script>

{#if tablePanelOpen}
	<aside
		class="flex h-full min-h-0 min-w-0 flex-col overflow-hidden rounded-lg border bg-surface-1 shadow-sm"
	>
		<div class="flex flex-wrap items-center gap-2 border-b px-3 py-2.5">
			<div class="mr-auto min-w-0">
				<div class="flex min-w-0 items-center gap-2">
					<Table2 class="size-4 shrink-0 text-muted-foreground" />
					<h2 class="truncate text-sm font-semibold" bind:this={tableHeadingElement} tabindex="-1">Resource Table</h2>
				</div>
				<p class="mt-0.5 text-xs text-muted-foreground">
					{tableModel.totalRows} resources{multiContext ? ` · ${contexts.length} contexts` : ""} · page {tableModel.safePageIndex + 1} of {tableModel.pageCount}{declaredColumnsNote(declared)}
				</p>
			</div>
			{#if group}
				<Button
					type="button" size="sm" variant="secondary" class="h-7 max-w-64 gap-1.5 px-2 text-xs"
					aria-label={`Show all groups, not only ${group.label}`} title={`Only ${group.label}. Select to show all groups.`}
					data-table-group={group.label} onclick={() => onGroupClear?.()}
				>
					<span class="truncate">{group.label}</span>
					<X class="size-3.5" />
				</Button>
			{/if}
			<div role="group" aria-label="Group resources" class="inline-flex items-center rounded-md border bg-background p-0.5">
				{#each groupings as [mode, label] (mode)}
					<Button
						type="button" size="sm" variant={tableModel.grouping === mode ? "secondary" : "ghost"}
						class="h-6 rounded-sm px-2 text-xs"
						aria-label={`Group resources: ${label}`} aria-pressed={tableModel.grouping === mode}
						onclick={() => setGrouping(mode)}
					>{label}</Button>
				{/each}
			</div>
			<Button
				type="button"
				variant="ghost"
				size="icon"
				class="size-7"
				onclick={() => (tablePanelOpen = false)}
				aria-label="Collapse resource table"
			>
				<PanelRightClose />
			</Button>
		</div>
		<div
			bind:this={tableViewportElement}
			bind:clientWidth={tableWidth}
			class="scrollbar-classic h-full min-h-0 flex-1 overflow-auto [&_[data-slot=table-container]]:overflow-visible"
		>
			<Table aria-label={`${title} resource table`} class={TABLE_CLASS} style={`min-width: ${tableMinWidth}px;`}>
				<colgroup>
					<col style="width: 36px;" />
					<col />
					<col style="width: 130px;" />
					{#if multiContext}<col style="width: 130px;" />{/if}
					<col style="width: 105px;" />
					{#if showKind}<col style="width: 100px;" />{/if}
					{#if tableModel.columnVisibility.ready}<col style="width: 70px;" />{/if}
					{#if tableModel.columnVisibility.restarts}<col style="width: 75px;" />{/if}
					{#if cpuVisible}<col style="width: 65px;" />{/if}
					{#if memoryVisible}<col style="width: 85px;" />{/if}
					{#if showOwner}<col style="width: 110px;" />{/if}
					{#each declared.items as column (printerSortColumn(column))}<col style={`width: ${declaredWidth(column.type)}px;`} />{/each}
					<col style="width: 65px;" />
					<col style="width: 40px;" />
				</colgroup>
				<TableHeader>
					<TableRow>
						<TableHead>
							<Checkbox
								aria-label="Select all rows on this page"
								checked={selectableRows.length > 0 && pickedRows === selectableRows.length}
								indeterminate={pickedRows > 0 && pickedRows < selectableRows.length}
								disabled={selectableRows.length === 0}
								onCheckedChange={(selected) => (selection = setSelected(selection, shownRows, selected))}
							/>
						</TableHead>
						<TableHead>{@render SortButton("name", "Name")}</TableHead>
						<TableHead>{@render SortButton("status", "Status")}</TableHead>
						{#if multiContext}<TableHead>{@render SortButton("context", "Context")}</TableHead>{/if}
						<TableHead>{@render SortButton("namespace", "Namespace")}</TableHead>
						{#if showKind}<TableHead>{@render SortButton("kind", "Kind")}</TableHead>{/if}
						{#if tableModel.columnVisibility.ready}<TableHead>{@render SortButton("ready", "Ready")}</TableHead>{/if}
						{#if tableModel.columnVisibility.restarts}<TableHead>{@render SortButton("restarts", "Restarts")}</TableHead>{/if}
						{#if cpuVisible}<TableHead>{@render SortButton("cpu", "CPU", CPU_USAGE_DESCRIPTION)}</TableHead>{/if}
						{#if memoryVisible}<TableHead>{@render SortButton("memory", "Memory", MEMORY_USAGE_DESCRIPTION)}</TableHead>{/if}
						{#if showOwner}<TableHead>Owner</TableHead>{/if}
						{#each declared.items as column (printerSortColumn(column))}
							{@const label = printerColumnLabel(column, declared.items)}
							<TableHead title={column.description ? `${label}: ${column.description}` : label}>{@render SortButton(printerSortColumn(column), column.name, undefined, label)}</TableHead>
						{/each}
						<TableHead>{@render SortButton("age", "Age")}</TableHead>
						<TableHead><span class="sr-only">Pin</span></TableHead>
					</TableRow>
				</TableHeader>
				<TableBody>
					{#if tableModel.entries.length === 0}
						<TableRow>
							<TableCell colspan={tableVisibleColumnCount} class={EMPTY_PAGE_CLASS}>
								No resources match current scope and filters.
							</TableCell>
						</TableRow>
					{:else}
						{#each tableModel.entries as entry (entry.key)}
							{#if entry.type === "group"}
								{@const visual = getResourceGroupVisual(entry.label)}
								{@const GroupIcon = visual.icon}
								<TableRow class="text-xs font-bold text-primary hover:bg-transparent">
									<TableCell
										colspan={tableVisibleColumnCount}
										data-sticky="app-group"
										class={cnfast("sticky z-20 !p-0 bg-background", STICKY_APP_GROUP_TOP)}
									>
				<Button
					type="button"
					variant="ghost"
					class="h-auto w-full justify-start rounded-none border-0 bg-muted/50 px-3 py-2 text-left text-inherit hover:bg-muted/60"
					onclick={() => toggleGroup(entry.key)}
					aria-expanded={!entry.collapsed}
				>
											{#if entry.collapsed}
												<ChevronRight class="size-4 shrink-0 text-muted-foreground" aria-hidden="true" />
											{:else}
												<ChevronDown class="size-4 shrink-0 text-muted-foreground" aria-hidden="true" />
											{/if}
											<GroupIcon class={cnfast("size-3.5 shrink-0", visual.className)} aria-hidden="true" />
											<span class="text-muted-foreground">{entry.label}</span>
											<small class="text-[0.6875rem] font-medium text-muted-foreground">
						{entry.count} resources on this page
					</small>
				</Button>
									</TableCell>
								</TableRow>
							{:else if entry.type === "type"}
								{@const visual = getResourceKindVisual(entry.kind)}
								{@const TypeIcon = visual.icon}
								<TableRow class="text-[0.72rem] font-bold uppercase text-foreground hover:bg-transparent">
									<TableCell
										colspan={tableVisibleColumnCount}
										data-sticky="type-group"
										class={cnfast("sticky z-10 !p-0 bg-card", STICKY_TYPE_GROUP_TOP)}
									>
				<Button
					type="button"
					variant="ghost"
					class={cnfast(
						"h-auto w-full justify-start rounded-none border-0 bg-card py-2 pr-3 text-left text-[0.6875rem] text-inherit hover:bg-muted/40",
						tableModel.groupedByGitOps ? "pl-6" : "pl-3",
					)}
					onclick={() => toggleGroup(entry.key)}
											aria-expanded={!entry.collapsed}
										>
											{#if entry.collapsed}
												<ChevronRight class="size-4 shrink-0 text-muted-foreground" aria-hidden="true" />
											{:else}
												<ChevronDown class="size-4 shrink-0 text-muted-foreground" aria-hidden="true" />
											{/if}
											<TypeIcon class={cnfast("size-3.5 shrink-0", visual.className)} aria-hidden="true" />
											<span>{entry.label}</span>
											<small class="text-[0.625rem] font-medium normal-case text-muted-foreground">
						{entry.count} on this page
					</small>
				</Button>
									</TableCell>
								</TableRow>
							{:else}
								{@const row = entry.resource}
								{@const metric = resourceMetricFor(metricsIndex, row, row.metrics)}
								{@const rowSelected = row === selectedPageRow}
								{@const rowReturned = lastOpenedKey !== null && resourceKey(row) === lastOpenedKey}
								<TableRow
									data-resource-kind={row.kind}
									data-resource-selected={rowSelected ? "true" : undefined}
									data-resource-returned={rowReturned ? "" : undefined}
									aria-current={rowReturned ? "true" : undefined}
									class={cnfast(ROW_CLASS, "cursor-pointer", rowSelected && SELECTED_ROW_CLASS, rowReturned && "bg-muted/40")}
									onclick={(event: MouseEvent) => {
										if (event.target instanceof Element && event.target.closest("button")) return;
										openRow(row);
									}}
								>
									<ResourceSelectCell {row} checked={isPicked(row)} onSelect={pick} />
									<TableCell class="font-medium">
										{#if !showKind}<span class="sr-only">{row.kind}</span>{/if}
										<CopyableText
											value={row.name}
											keepSuffix={row.kind === "Pod" ? row.name.match(/-[a-z0-9]{4,6}$/i)?.[0].length : 0}
											label="resource name"
											onActivate={() => openRow(row)}
											actionLabel={`Open resource ${row.name}`}
											active={rowSelected}
										/>
									</TableCell>
									<TableCell>
									<ResourceTableStatus resource={row} active={updatesCurrent} />
									</TableCell>
								{#if multiContext}<TableCell><span class="block min-w-0 truncate" title={row.cluster}>{row.cluster}</span></TableCell>{/if}
								<TableCell>
									<span class="block min-w-0 truncate" title={row.namespace ?? EMPTY_CELL}>{row.namespace ?? EMPTY_CELL}</span>
								</TableCell>
								{#if showKind}
									<TableCell>
										<span class="block min-w-0 truncate" title={row.kind}>{row.kind}</span>
									</TableCell>
								{/if}
									{#if tableModel.columnVisibility.ready}
										<TableCell>
											{@const ready = resourceReadyChip(row)}
											{#if ready}
												<Badge variant={statusBadgeVariant(ready.tone)} class={statusBadgeClass(ready.tone)}>
													{ready.value}
												</Badge>
											{:else}
												<span title={READINESS_NOT_REPORTED} aria-label={READINESS_NOT_REPORTED}>{row.ready ?? EMPTY_CELL}</span>
											{/if}
										</TableCell>
									{/if}
									{#if tableModel.columnVisibility.restarts}
										<TableCell>
											{#if row.restarts === undefined || row.restarts === null}
												<span class="flex justify-center" title={RESTART_COUNT_NOT_REPORTED} aria-label={RESTART_COUNT_NOT_REPORTED}>{EMPTY_CELL}</span>
											{:else if row.restarts === 0}
												<span class="flex justify-center">{row.restarts}</span>
											{:else}
												{@const restartTone = row.restarts > 5 ? "error" : "warning"}
												<span class="flex justify-center">
													<Badge variant={statusBadgeVariant(restartTone)} class={statusBadgeClass(restartTone)}>
														{row.restarts}
													</Badge>
												</span>
											{/if}
										</TableCell>
									{/if}
									{#if cpuVisible}
											<TableCell title={CPU_USAGE_DESCRIPTION} aria-label={`CPU usage ${formatCpuMillicores(metric?.cpuMillicores)}`}>{formatCpuMillicores(metric?.cpuMillicores)}</TableCell>
									{/if}
									{#if memoryVisible}
											<TableCell title={MEMORY_USAGE_DESCRIPTION} aria-label={`Memory usage ${formatMemoryBytes(metric?.memoryBytes)}`}>{formatMemoryBytes(metric?.memoryBytes)}</TableCell>
									{/if}
									{#if showOwner}
										<TableCell>
											{@const owner = gitOpsOwnership(row)?.ownerName ?? row.helmRelease ?? EMPTY_CELL}
											<span class="block min-w-0 truncate" title={owner}>{owner}</span>
										</TableCell>
									{/if}
									{#each declared.items as column (printerSortColumn(column))}
										{@const cell = printerCell(row, column)}
										<TableCell>
											{#if cell?.time}
												<TimestampText value={cell.time} relative={cell.text} />
											{:else}
												<span class="block min-w-0 truncate" title={printerCellTitle(row, column)}>{cell?.text ?? EMPTY_CELL}</span>
											{/if}
										</TableCell>
									{/each}
									<TableCell><TimestampText value={row.createdAt} relative={row.age} /></TableCell>
									<TableCell>
										<Button
											type="button"
											variant="ghost"
											size="icon"
											class="size-7"
											aria-label={`${pinnedResourceKeySet.has(resourceKey(row)) ? "Unpin" : "Pin"} ${row.kind} ${row.name}`}
											onclick={(event: MouseEvent) => {
												event.stopPropagation();
												onResourcePinToggle(row);
											}}
											onkeydown={(event: KeyboardEvent) => event.stopPropagation()}
										>
											<Pin
												class={pinnedResourceKeySet.has(resourceKey(row)) ? "fill-current" : ""}
											/>
										</Button>
									</TableCell>
								</TableRow>
							{/if}
						{/each}
					{/if}
				</TableBody>
			</Table>
		</div>
		<ResourceBulkBar {client} {kubeconfigSourceKey} {scopeKey} {contexts} {selection} shown={shownRows} matching={tableModel.displayRows}
			onSelectMatching={() => (selection = setSelected(selection, tableModel.displayRows, true))} onClear={clearSelection} />
		<div class="grid grid-cols-[auto_1fr_auto] items-center gap-2 border-t px-3 py-2 text-xs text-muted-foreground">
			<Button
				variant="outline"
				size="sm"
				disabled={tableModel.safePageIndex === 0}
				onclick={() => (pageIndex = Math.max(0, tableModel.safePageIndex - 1))}
			>
				Previous
			</Button>
			<div class="grid grid-cols-2 text-center">
				<span>{tableModel.totalRows} total rows</span>
				<span>Page {tableModel.safePageIndex + 1} of {tableModel.pageCount}</span>
			</div>
			<Button
				variant="outline"
				size="sm"
				disabled={tableModel.safePageIndex >= tableModel.pageCount - 1}
				onclick={() =>
					(pageIndex = Math.min(
						tableModel.pageCount - 1,
						tableModel.safePageIndex + 1,
					))}
			>
				Next
			</Button>
		</div>
	</aside>
{:else}
	<aside
		class="flex h-full min-h-[400px] w-12 shrink-0 flex-col items-center overflow-hidden rounded-lg border bg-surface-1 shadow-sm"
	>
		<div class="flex w-full justify-center border-b p-2">
			<Button
				type="button"
				variant="ghost"
				size="icon"
				class="size-7"
				onclick={() => (tablePanelOpen = true)}
				aria-label="Show resource table"
			>
				<PanelRightOpen />
			</Button>
		</div>
		<Button
			type="button"
			variant="ghost"
			class="h-auto min-h-0 w-full flex-1 flex-col gap-2 rounded-none border-0 px-2 py-3 text-muted-foreground hover:bg-transparent hover:text-foreground"
			onclick={() => (tablePanelOpen = true)}
			aria-label="Show resource table"
		>
			<Table2 class="size-4 shrink-0" />
			<span class="[writing-mode:vertical-rl] text-xs font-semibold">Table</span>
		</Button>
	</aside>
{/if}

{#snippet SortButton(column: ResourceSortColumn, label: string, description?: string, spokenLabel = label)}
	<Button
		type="button"
		variant="ghost"
		size="xs"
		class="h-auto max-w-full gap-1 border-0 bg-transparent p-0 text-left text-inherit hover:bg-transparent"
		onclick={() => toggleSort(column)}
		aria-label={`Sort by ${spokenLabel}${description ? `. ${description}` : ""}`}
		title={description}
	>
		{#if column.startsWith("printer:")}<span class="min-w-0 truncate">{label}</span>{:else}{label}{/if}
		{#if sort.id === column && sort.desc}<ArrowDown class="size-3" aria-hidden="true" />{:else if sort.id === column}<ArrowUp class="size-3" aria-hidden="true" />{:else}<ChevronsUpDown class="size-3" aria-hidden="true" />{/if}
	</Button>
{/snippet}
