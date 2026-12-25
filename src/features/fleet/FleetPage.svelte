<script lang="ts">
	import { createQueries, useQueryClient } from "@tanstack/svelte-query";
	import { RefreshCw, Server } from "lucide-svelte";
	import AreaPage from "@/components/AreaPage.svelte";
	import { Button, SegmentedControl, Select, SelectContent, SelectGroup, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/svelte";
	import type { AreaPageProps } from "@/lib/area-props";
	import type { DeliveryObjectRef } from "@/lib/delivery-types";
	import { finiteRead } from "@/lib/finite-read-lifecycle";
	import { createFleetLabelStore } from "@/lib/fleet-labels";
	import type { FleetContextReport } from "@/lib/fleet-types";
	import { messageFromFriendlyError } from "@/lib/friendly-errors";
	import { queryKeys } from "@/lib/queryKeys";
	import { cancelledQueryRetry } from "@/lib/query-retry";
	import { getFleetApiCompatibility, getFleetContext } from "@/lib/tauri-fleet";
	import {
		contextCount,
		findingNotes,
		findingRows,
		FLEET_GROUPINGS,
		type FleetContextRead,
		type FleetGrouping,
		fleetGroups,
		fleetHeadline,
		type FleetRead,
		omittedCount,
	} from "./fleet-model";
	import { fleetObjectResource } from "./fleet-objects";
	import FleetApis from "./FleetApis.svelte";
	import FleetCertificates from "./FleetCertificates.svelte";
	import FleetContextCard from "./FleetContextCard.svelte";
	import FleetLabelsDialog from "./FleetLabelsDialog.svelte";
	import FleetRows from "./FleetRows.svelte";
	import FleetSection from "./FleetSection.svelte";

	let { client, contexts, namespaces, kubeconfigEnvVar, ready, onOpenResource, onBack }: AreaPageProps & { onBack: () => void } = $props();

	const queryClient = useQueryClient();
	const labels = createFleetLabelStore();
	let grouping = $state<FleetGrouping>("none");
	/** A group key, or `all`. */
	let shownGroup = $state("all");
	let baselineContext = $state<string>();
	let editingLabels = $state<string | null>(null);
	/** The contexts whose TLS Secrets the user asked for. It lives as long as this page and is never stored. */
	let tlsContexts = $state.raw<ReadonlySet<string>>(new Set());
	let check = $state.raw<{ targetVersion: string | undefined } | null>(null);

	// Only the user starts another read, because each one can list whole contexts.
	const readOptions = { staleTime: 30_000, retry: cancelledQueryRetry, refetchOnWindowFocus: false, refetchOnReconnect: false };
	const scope = (context: string) => ({ clusterContext: context, namespaces: [...namespaces], kubeconfigEnvVar });
	const contextQueries = createQueries(() => ({
		queries: contexts.map((context) => {
			const includeTlsSecrets = tlsContexts.has(context);
			return {
				...finiteRead({
					queryKey: queryKeys.fleetContext(context, namespaces, includeTlsSecrets, kubeconfigEnvVar),
					label: "fleet.context",
					read: (request) => getFleetContext(client, scope(context), includeTlsSecrets, request),
				}),
				...readOptions,
				enabled: ready,
				...(includeTlsSecrets && {
					gcTime: 0,
					// The report without TLS Secrets stays in place while they are read.
					placeholderData: () => queryClient.getQueryData<FleetContextReport>(queryKeys.fleetContext(context, namespaces, false, kubeconfigEnvVar)),
				}),
			};
		}),
	}));
	const apiQueries = createQueries(() => ({
		queries: check === null ? [] : contexts.map((context) => ({
			...finiteRead({
				queryKey: queryKeys.fleetApis(context, namespaces, check?.targetVersion, kubeconfigEnvVar),
				label: "fleet.apis",
				read: (request) => getFleetApiCompatibility(client, scope(context), check?.targetVersion, request),
			}),
			...readOptions,
			enabled: ready,
		})),
	}));

	interface ReadState<Report> {
		data: Report | undefined;
		error: unknown;
		isError: boolean;
		isFetching: boolean;
		isPlaceholderData: boolean;
	}
	/** A failed refresh drops the report before it, because its counts no longer describe the context. */
	function settle<Report>(context: string, query: ReadState<Report> | undefined): FleetRead<Report> {
		if (query?.isError && !query.isFetching) return { context, state: "failed", message: messageFromFriendlyError(query.error) };
		if (!query?.data || query.isError) return { context, state: "reading" };
		return { context, state: "read", report: query.data, refreshing: query.isFetching, readingTlsSecrets: query.isPlaceholderData };
	}
	const reads = $derived(contexts.map((context, index): FleetContextRead => settle(context, contextQueries[index])));
	const headline = $derived(fleetHeadline(reads));
	const withReport = $derived(reads.flatMap((read) => (read.state === "read" ? [read.report] : [])));
	const baseline = $derived(withReport.find(({ cluster }) => cluster === baselineContext));

	const groups = $derived(grouping === "none" ? [] : fleetGroups(contexts, $labels, grouping));
	const filter = $derived(groups.some(({ key }) => key === shownGroup) ? shownGroup : "all");
	const shownGroups = $derived(grouping === "none"
		? [{ key: "all", label: "Contexts", contexts: [...contexts] }]
		: groups.filter(({ key }) => filter === "all" || key === filter));
	const shown = $derived(new Set(shownGroups.flatMap((group) => group.contexts)));
	const shownReads = $derived(reads.filter(({ context }) => shown.has(context)));
	const groupOptions = $derived([{ value: "all", label: "All contexts" }, ...groups.map(({ key, label }) => ({ value: key, label }))]);

	const findings = $derived(findingRows(shownReads));
	const findingsOmitted = $derived(omittedCount(shownReads, "findingsOmitted"));
	const missingFindings = $derived(findingNotes(shownReads));
	const apiReads = $derived(check === null ? null : contexts.map((context, index) => settle(context, apiQueries[index])).filter(({ context }) => shown.has(context)));

	/** A slow context does not hold a refresh of the others. */
	const idle = $derived([...contextQueries, ...apiQueries].filter(({ isFetching }) => !isFetching));
	function refresh() {
		for (const query of idle) void query.refetch();
	}
	function checkApis(targetVersion: string | undefined) {
		if (check && check.targetVersion === targetVersion) {
			for (const query of apiQueries) if (!query.isFetching) void query.refetch();
			return;
		}
		check = { targetVersion };
	}
	const open = (object: DeliveryObjectRef) => onOpenResource(fleetObjectResource(object));
</script>

<AreaPage icon={Server} title="Fleet" context={contextCount(contexts.length)} backLabel="Back to overview" {onBack}>
	{#snippet actions()}
		<Button type="button" variant="outline" size="sm" disabled={!ready || idle.length === 0} onclick={refresh}>
			<RefreshCw data-icon="inline-start" />Refresh fleet
		</Button>
	{/snippet}

	<section aria-label="Fleet contexts" class="@container flex min-w-0 flex-col gap-3 text-xs">
		<p role="status" class={headline.complete ? "font-medium" : "font-medium text-amber-700 dark:text-amber-300"}>{headline.text}</p>
		<div class="flex flex-wrap items-center gap-x-4 gap-y-2">
			<div class="flex items-center gap-2">
				<span aria-hidden="true" class="text-muted-foreground">Group by</span>
				<SegmentedControl value={grouping} options={[...FLEET_GROUPINGS]} onChange={(value: FleetGrouping) => { grouping = value; shownGroup = "all"; }} ariaLabel="Group contexts" />
			</div>
			{#if grouping !== "none"}
				<Select value={filter} items={groupOptions} onValueChange={(value: string) => (shownGroup = value)}>
					<SelectTrigger class="max-w-56" ariaLabel="Show group"><SelectValue /></SelectTrigger>
					<SelectContent>
						<SelectGroup>
							{#each groupOptions as option (option.value)}<SelectItem value={option.value} label={option.label}>{option.label}</SelectItem>{/each}
						</SelectGroup>
					</SelectContent>
				</Select>
			{/if}
			<div class="flex min-w-0 items-center gap-2">
				<span aria-hidden="true" class="text-muted-foreground">Compare with</span>
				<Select
					value={baseline?.cluster ?? ""}
					items={withReport.map(({ cluster }) => ({ value: cluster, label: cluster }))}
					disabled={withReport.length === 0}
					onValueChange={(value: string) => (baselineContext = value)}
				>
					<SelectTrigger class="max-w-56" ariaLabel="Baseline context"><SelectValue placeholder="Choose a baseline" /></SelectTrigger>
					<SelectContent>
						<SelectGroup>
							{#each withReport as { cluster } (cluster)}<SelectItem value={cluster} label={cluster}>{cluster}</SelectItem>{/each}
						</SelectGroup>
					</SelectContent>
				</Select>
			</div>
		</div>
		{#if baselineContext && !baseline && contexts.includes(baselineContext)}
			<p class="wrap-anywhere text-muted-foreground">Nothing is compared, because the baseline {baselineContext} has no report.</p>
		{/if}
		{#each shownGroups as group (group.key)}
			{#if grouping !== "none"}<h3 class="font-heading text-sm font-semibold wrap-anywhere">{group.label} {group.contexts.length}</h3>{/if}
			<ul aria-label={group.label} class="grid gap-3 @2xl:grid-cols-2 @5xl:grid-cols-3">
				{#each reads.filter(({ context }) => group.contexts.includes(context)) as read (read.context)}
					<li class="min-w-0">
						<FleetContextCard {read} {baseline} labels={$labels.get(read.context) ?? {}} onEditLabels={() => (editingLabels = read.context)} />
					</li>
				{/each}
			</ul>
		{/each}
	</section>

	<!-- Zero is a result only when nothing is missing. -->
	<FleetSection name="Findings" heading={findings.length === 0 && missingFindings.length > 0 ? "Findings" : `Findings ${findings.length}`} notes={missingFindings}>
		{#if findings.length > 0}
			<FleetRows rows={findings} onOpen={open} />
		{:else}
			<p class="text-muted-foreground">{missingFindings.length > 0 ? "No findings in what was read." : "No findings."}</p>
		{/if}
		{#if findingsOmitted > 0}<p class="text-muted-foreground">{findingsOmitted} more are not listed.</p>{/if}
	</FleetSection>

	<FleetCertificates
		reads={shownReads}
		unasked={contexts.filter((context) => shown.has(context) && !tlsContexts.has(context))}
		{ready}
		onReadTlsSecrets={(asked) => (tlsContexts = new Set([...tlsContexts, ...asked]))}
		onOpen={open}
	/>

	<FleetApis reads={apiReads} {ready} onCheck={checkApis} onOpen={open} />
</AreaPage>

{#if editingLabels !== null}
	{@const context = editingLabels}
	<FleetLabelsDialog
		{context}
		labels={$labels.get(context) ?? {}}
		onSave={(next) => labels.setLabels(context, next)}
		onClose={() => (editingLabels = null)}
	/>
{/if}
