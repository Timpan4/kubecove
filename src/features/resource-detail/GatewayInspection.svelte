<script lang="ts">
	import { createQuery, useQueryClient } from "@tanstack/svelte-query";
	import { onDestroy } from "svelte";
	import FriendlyError from "@/components/FriendlyError.svelte";
	import { Badge, Button, Spinner } from "@/components/ui/svelte";
	import { createFiniteReadRequest, finiteRead } from "@/lib/finite-read-lifecycle";
	import { conditionDetail, inspectionSections, targetName, type GatewayCard, type GatewayTarget } from "@/lib/gateway-inspection";
	import { loadingDelay } from "@/lib/loading-delay.svelte";
	import { queryKeys } from "@/lib/queryKeys";
	import { getSettingsSnapshot } from "@/lib/settings-store";
	import { cancelBackendRequests, getDynamicResourceDetails, getGatewayInspection, getResourceDetails, isAppError, type TauriClient } from "@/lib/tauri";
	import type { ResourceSummary } from "@/lib/types";
	import { compactToneBadgeClass, toneBadgeVariant } from "./detailPresentation";
	import { buildResourceDetailReadSpec } from "./resourceDetailReadSpec";

	let { client, resource, uid, resourceVersion, kubeconfigSourceKey, formatFullTimestamp, onInspect }: {
		client: TauriClient;
		resource: ResourceSummary;
		uid: string | undefined;
		/** Changes when a watch refreshes the details, so this read follows it. */
		resourceVersion: string;
		kubeconfigSourceKey: string | undefined;
		formatFullTimestamp: (timestamp: string) => string;
		onInspect: (resource: ResourceSummary) => void;
	} = $props();

	const cache = useQueryClient();
	const inspection = createQuery(() => {
		const { cluster, kind, name, namespace } = resource;
		const source = kubeconfigSourceKey;
		return {
			...finiteRead({
				queryKey: queryKeys.gatewayInspection(resource, source),
				label: "detail.gateway",
				read: (request) => getGatewayInspection(client, cluster, kind, name, namespace ?? "", source, request),
			}),
			retry: false,
			// Another tab unmounts this panel, and a watch can change the object meanwhile.
			refetchOnMount: "always",
		};
	});
	const loading = loadingDelay(() => inspection.isPending);
	const data = $derived(inspection.data);
	const replaced = $derived(Boolean(data?.uid && uid && data.uid !== uid));
	const sections = $derived(data ? inspectionSections(data) : []);

	let readVersion: string | undefined;
	$effect(() => {
		const version = resourceVersion;
		// A refetch joins a first read that is still pending, so a change waits for it to settle.
		if (inspection.isPending) {
			readVersion ??= version;
			return;
		}
		if (readVersion !== undefined && readVersion !== version) void inspection.refetch();
		readVersion = version;
	});

	let opening = $state("");
	/** Why an object did not open, and the button that asked for it. */
	let openFailure = $state<{ button: string; text: string }>();
	onDestroy(() => {
		if (opening) void cancelBackendRequests(client, opening).catch(() => {});
		opening = "";
	});

	// A refresh can move cards, so the title names one. The UID ends a failure once a refresh finds the replacement.
	const buttonKey = (card: string, target: GatewayTarget) => `${card}:${targetName(target)}:${target.uid ?? ""}`;

	async function open(target: GatewayTarget, button: string) {
		if (opening) return;
		const { cluster } = resource;
		const source = kubeconfigSourceKey;
		const request = createFiniteReadRequest("gateway", "gateway-target");
		const id = request.requestId;
		const cancellable = { ...request, cancelScope: id };
		const namespace = target.namespace ?? undefined;
		opening = id;
		openFailure = undefined;
		try {
			const settings = getSettingsSnapshot();
			const details = target.dynamic
				? await getDynamicResourceDetails(client, cluster, target.resourceKind, target.name, namespace, source, settings.yamlViewModeDefault, settings.yamlEncodingDefault, cancellable)
				: await getResourceDetails(client, cluster, target.resourceKind.kind, target.name, namespace, source, cancellable);
			if (opening !== id || source !== kubeconfigSourceKey) return;
			const { summary } = details;
			if (summary.cluster !== cluster || summary.kind !== target.resourceKind.kind || summary.name !== target.name ||
				(summary.namespace ?? null) !== target.namespace || (target.uid && summary.uid && summary.uid !== target.uid)) {
				openFailure = { button, text: `${targetName(target)} was replaced since this read. Refresh and try again.` };
				return;
			}
			const spec = buildResourceDetailReadSpec(summary, source, settings.yamlViewModeDefault, settings.yamlEncodingDefault);
			cache.setQueryData(spec.detailsQueryKey, details);
			onInspect(summary);
		} catch (cause) {
			if (opening !== id) return;
			const kind = isAppError(cause) ? cause.kind : undefined;
			const text = kind === "notFound" ? `${targetName(target)} was not found.`
				: kind === "forbidden" ? `Permission denied for ${targetName(target)}.`
				: `Could not read ${targetName(target)}.`;
			openFailure = { button, text };
		} finally {
			if (opening === id) opening = "";
		}
	}
</script>

{#snippet evidence(card: GatewayCard)}
	<div role="group" aria-label={card.title} class="flex min-w-0 flex-col gap-2 rounded-md border bg-background/70 p-3">
		<div class="flex flex-wrap items-center gap-2">
			<span class="min-w-0 break-all text-xs font-semibold">{card.title}</span>
			{#if card.verdict}
				<Badge variant={toneBadgeVariant(card.verdict.tone)} class={`${compactToneBadgeClass(card.verdict.tone)} h-auto max-w-full whitespace-normal wrap-anywhere`}>
					{card.verdict.text}
				</Badge>
			{/if}
		</div>
		{#if card.rows.length}
			<dl class="grid grid-cols-[7rem_minmax(0,1fr)] gap-x-3 gap-y-1 text-xs">
				<!-- Labels can repeat: a backend's kind is one. -->
				{#each card.rows as row}
					<dt class="text-muted-foreground">{row.label}</dt>
					<dd class="wrap-anywhere">{row.value}</dd>
				{/each}
			</dl>
		{/if}
		{#each card.conditions as condition}
			<div class="border-t pt-2 text-xs">
				<div class="wrap-anywhere font-semibold">{condition.type}: {condition.status}{condition.reason ? ` · ${condition.reason}` : ""}</div>
				{#if condition.message}<div class="wrap-anywhere text-muted-foreground">{condition.message}</div>{/if}
				<div class="wrap-anywhere text-muted-foreground">{conditionDetail(condition)}</div>
			</div>
		{/each}
		<!-- Above the buttons it takes the place of the clicked one, so it is in view. -->
		{#if openFailure && [...card.similar, ...card.next].some((target) => buttonKey(card.title, target) === openFailure?.button)}
			<p role="status" class="wrap-anywhere text-xs text-destructive">{openFailure.text}</p>
		{/if}
		{#if card.similar.length}{@render openButtons(card.similar, card.title, "Similar objects:")}{/if}
		{#if card.next.length}{@render openButtons(card.next, card.title)}{/if}
	</div>
{/snippet}

{#snippet openButtons(targets: GatewayTarget[], card: string, label?: string)}
	<div class="flex flex-wrap items-center gap-2">
		{#if label}<span class="text-xs text-muted-foreground">{label}</span>{/if}
		{#each targets as target}
			<Button type="button" variant="outline" size="sm" class="h-auto min-h-7 max-w-full whitespace-normal break-all" disabled={Boolean(opening)} onclick={() => open(target, buttonKey(card, target))}>
				Open {targetName(target)}
			</Button>
		{/each}
	</div>
{/snippet}

<section class="flex shrink-0 flex-col gap-3 rounded-md border bg-background/30 p-3" aria-label="Gateway API evidence">
	<div class="flex flex-wrap items-center justify-between gap-2">
		<div class="text-xs font-semibold uppercase text-muted-foreground">Gateway API evidence</div>
		<Button type="button" variant="outline" size="sm" disabled={inspection.isFetching} onclick={() => inspection.refetch()}>
			Refresh evidence
		</Button>
	</div>
	{#if loading.active}
		{#if loading.shown}
			<div role="status" class="flex items-center gap-2 text-xs text-muted-foreground"><Spinner /> Reading Gateway API objects</div>
		{/if}
	{:else if inspection.isError && !data}
		<FriendlyError error={inspection.error} context={{ operation: "detailsLoad", fallbackTitle: "Failed to read Gateway API objects" }} />
	{:else if data}
		{#if inspection.isError}
			<p role="status" class="text-xs text-muted-foreground">Could not refresh this evidence. Showing the last successful read.</p>
		{/if}
		{#if !data.installed}
			<p role="status" class="text-xs">Not installed. This cluster does not serve {data.kind} in gateway.networking.k8s.io.</p>
		{:else}
			{#if replaced}
				<p role="status" class="text-xs text-destructive">This evidence is for a replacement object with a different UID.</p>
			{/if}
			<p class="text-xs text-muted-foreground">
				{data.apiVersion} · Generation {data.generation ?? "unknown"} · Read {formatFullTimestamp(data.readAt)}
			</p>
			{#each sections as section}
				<div class="flex min-w-0 flex-col gap-2">
					<div class="text-xs"><span class="font-semibold">{section.title}</span> <span class="text-muted-foreground">{section.source}</span></div>
					{#each section.notes as note}<p class="wrap-anywhere text-xs">{note}</p>{/each}
					{#each section.cards as card}{@render evidence(card)}{/each}
				</div>
			{/each}
			<p class="text-xs text-muted-foreground">
				Reachability is not tested. Accepted status and ready endpoints do not prove that requests reach a backend.
			</p>
		{/if}
	{/if}
</section>
