<script lang="ts">
	let advancedMetadataOpen = $state(false);
	let rawStatusKey = $state<string | null>(null);
	import { ExternalLink } from "lucide-svelte";
	import ResourceTimeline from "./ResourceTimeline.svelte";
	import FriendlyError from "@/components/FriendlyError.svelte";
	import HealthAssessmentBadge from "@/components/HealthAssessmentBadge.svelte";
	import {
		Badge,
		Button,
		Spinner,
		Table,
		TableBody,
		TableCell,
		TableHead,
		TableHeader,
		TableRow,
		TabsContent,
	} from "@/components/ui/svelte";
	import {
		conditionStatusTone,
		resourceReadyLabel,
		resourceReadyTone,
		resourceStatusTone,
	} from "./helpers";
	import type { IncidentSignal, IncidentSignalValuePart } from "./helpers";
	import { metadataBadgeStyle, incidentToneClass, toneBadgeVariant, compactToneBadgeClass, restartsTone, containerTone, containerReadyLabel, containerStateLabel } from "./detailPresentation";
	import { loadingDelay } from "@/lib/loading-delay.svelte";
	import type { ResourceDetailSection } from "@/lib/types";
	import FluxAutomationSection from "./FluxAutomationSection.svelte";
	import PodImagePullEvidence from "./PodImagePullEvidence.svelte";
	import { imagePullEvidence } from "./pod-image-pull-evidence";
	import { inventoryStatus } from "@/features/resources/inventory-status";

	let {
		children,
		storage,
		diagnosis,
		client,
		kubeconfigSourceKey,
		requestPath,
		detailsQuery,
		eventsQuery,
		detailResource,
		automationTarget,
		resourceKey,
		conditionRows,
		containerRows,
		metadataRows,
		statusDetails,
		curatedMetadata,
		visibleMetadataLabels,
		visibleMetadataAnnotations,
		topIncidentSignals,
		incidentTimeline,
		onOpenHelmRelease,
		requiredPermission,
		metadataLabelsExpanded = $bindable(false),
		metadataAnnotationsExpanded = $bindable(false),
		formatFullTimestamp,
	} = $props();
	const detailsLoading = loadingDelay(() => detailsQuery.isPending);
	const signalsLoading = loadingDelay(() => eventsQuery.isPending);
	const inventory = $derived(inventoryStatus(detailResource));
	const detailSections: ResourceDetailSection[] = $derived(detailsQuery.data?.detailSections ?? []);
	const imagePullRows = $derived(detailResource.dynamic || detailResource.apiVersion !== "v1" ? [] : imagePullEvidence(detailsQuery.data?.status, detailResource.kind));

	function signalValueParts(signal: IncidentSignal): IncidentSignalValuePart[] {
		return signal.valueParts ?? [{ kind: "text", text: signal.value }];
	}
</script>

<TabsContent value="details" class="min-h-0">
		{@render children()}
		{#if detailsLoading.active}
			{#if detailsLoading.shown}
				<div class="flex min-h-32 items-center justify-center gap-2 text-muted-foreground">
					<Spinner />
					<span>Loading details</span>
				</div>
			{/if}
		{:else if detailsQuery.isError && !detailsQuery.data}
			<FriendlyError
				error={detailsQuery.error}
				context={{
					operation: "detailsLoad",
					fallbackTitle: "Failed to load details",
					requiredPermission: requiredPermission ?? undefined,
					permissionSourceLabel: "Resource details",
				}}
			/>
		{:else}
				<div class="flex flex-col gap-3">
					{#if detailsQuery.isError}
						<p class="text-muted-foreground text-xs">Could not refresh details. Showing the last successful read.</p>
					{/if}
					<div class="flex flex-wrap gap-2">
						<Badge variant="outline">{detailResource.kind}</Badge>
						<Badge variant="outline">{detailResource.namespace ?? "cluster"}</Badge>
						<HealthAssessmentBadge assessment={detailResource.healthAssessment} details />
						{#if resourceReadyLabel(detailResource)}
							<Badge
								variant={toneBadgeVariant(resourceReadyTone(detailResource))}
								class={compactToneBadgeClass(resourceReadyTone(detailResource))}
							>
								Ready {resourceReadyLabel(detailResource)}
							</Badge>
						{/if}
						<Badge
							variant={toneBadgeVariant(restartsTone(detailResource.restarts))}
							class={compactToneBadgeClass(restartsTone(detailResource.restarts))}
						>
							Restarts {detailResource.restarts ?? "not reported"}
						</Badge>
						{#if detailResource.ownerRef}
							<Badge variant="outline" class="max-w-full truncate rounded-full px-2 py-0 text-[0.6875rem] shadow-none">
								Owner {detailResource.ownerRef}
							</Badge>
						{/if}
						{#if detailResource.helmRelease && onOpenHelmRelease}
							<Button
							type="button"
							variant="outline"
							size="sm"
							onclick={() =>
								onOpenHelmRelease?.(detailResource.helmRelease ?? "", detailResource.namespace, detailResource.cluster)}
						>
							<ExternalLink data-icon="inline-start" />
							Open Helm release
						</Button>
					{/if}
				</div>
				<PodImagePullEvidence evidence={imagePullRows} />
				{@render diagnosis?.()}
				{#if automationTarget}<FluxAutomationSection {client} cluster={detailResource.cluster} target={automationTarget} {kubeconfigSourceKey} {formatFullTimestamp} />{/if}
				<section class="rounded-md border border-primary/30 bg-primary/5 p-3">
					<div class="flex flex-wrap items-start justify-between gap-2">
						<div class="min-w-0">
							<div class="text-xs font-semibold uppercase text-muted-foreground">Incident summary</div>
							<div class="mt-1 break-words text-sm font-semibold">
								{detailResource.kind}/{detailResource.name}
							</div>
							{#if inventory}<p class="mt-1 break-words text-xs">{inventory}</p>{/if}
						</div>
						<div class="flex flex-wrap justify-end gap-1.5">
							{#if detailResource.status && !inventory}
								<Badge
									variant={toneBadgeVariant(resourceStatusTone(detailResource.status))}
									class={compactToneBadgeClass(resourceStatusTone(detailResource.status))}
								>
									{detailResource.status}
								</Badge>
							{/if}
							{#if detailResource.ready}
								<Badge
									variant={toneBadgeVariant(resourceReadyTone(detailResource))}
									class={compactToneBadgeClass(resourceReadyTone(detailResource))}
								>
									Ready {resourceReadyLabel(detailResource)}
								</Badge>
							{/if}
							{#if detailResource.restarts !== undefined && detailResource.restarts > 0}
								<Badge
									variant={toneBadgeVariant(restartsTone(detailResource.restarts))}
									class={compactToneBadgeClass(restartsTone(detailResource.restarts))}
								>
									{detailResource.restarts} restarts
								</Badge>
							{/if}
						</div>
					</div>
					<div class="mt-3 flex flex-col gap-2">
						{#if signalsLoading.active && !signalsLoading.shown}
							<!-- The events read has not passed the loading delay. -->
						{:else if topIncidentSignals.length === 0}
							<div class="rounded-md border bg-surface-0 px-3 py-2 text-xs text-muted-foreground">
								{signalsLoading.shown
									? "Checking events and status signals..."
									: eventsQuery.isLoadingError
										? "Status loaded; event signals are unavailable."
										: "No active incident signals for this resource."}
							</div>
						{:else}
							{#each topIncidentSignals as signal (signal.id)}
								<div
									class={`flex items-start justify-between gap-2 rounded-md border border-l-4 px-2.5 py-1.5 ${incidentToneClass(signal.tone)}`}
								>
							<div class="min-w-0">
								<div class="text-xs font-semibold">{signal.label}</div>
								<div class="mt-1 break-words text-xs leading-snug text-muted-foreground">
									{#each signalValueParts(signal) as part}
										{#if part.kind === "timestamp"}
											<time datetime={part.value} title={formatFullTimestamp(part.value)}>
												{formatFullTimestamp(part.value)}
											</time>
										{:else}
											{part.text}
										{/if}
									{/each}
								</div>
							</div>
									<Badge
										variant={toneBadgeVariant(signal.tone)}
										class={compactToneBadgeClass(signal.tone)}
									>
										{signal.source}
									</Badge>
								</div>
							{/each}
						{/if}
					</div>
				</section>
				{@render requestPath()}
				{#key resourceKey}
					<ResourceTimeline items={incidentTimeline} resourceKind={detailResource.kind} />
				{/key}
				{@render storage?.()}
				{#if conditionRows.length > 0}
					<section class="flex flex-col gap-2">
						<div class="text-xs font-semibold uppercase text-muted-foreground">Conditions</div>
						<div class="overflow-hidden rounded-md border bg-background/80">
							<Table>
								<TableHeader>
									<TableRow>
										<TableHead>Condition</TableHead>
										<TableHead>Status</TableHead>
										<TableHead>Reason</TableHead>
									<TableHead>Last transition</TableHead>
									</TableRow>
								</TableHeader>
								<TableBody>
									{#each conditionRows as condition (condition.type)}
										{@const tone = conditionStatusTone(condition, detailResource)}
										<TableRow>
											<TableCell>{condition.type}</TableCell>
											<TableCell>
												<Badge
													variant={toneBadgeVariant(tone)}
													class={compactToneBadgeClass(tone)}
												>
													{condition.status}
												</Badge>
											</TableCell>
									<TableCell class="max-w-72 whitespace-normal break-words">
										<div>{condition.reason ?? "-"}</div>
										{#if condition.message}
											<div class="mt-1 text-muted-foreground">{condition.message}</div>
										{/if}
									</TableCell>
											<TableCell class="whitespace-nowrap">
												{#if condition.lastTransitionTime}
													<time
														datetime={condition.lastTransitionTime}
														title={formatFullTimestamp(condition.lastTransitionTime)}
													>
														{formatFullTimestamp(condition.lastTransitionTime)}
													</time>
												{:else}
													-
												{/if}
											</TableCell>
								</TableRow>
									{/each}
								</TableBody>
							</Table>
						</div>
					</section>
				{/if}
				{#each detailSections as section (section.title)}
					<section class="rounded-md border bg-background/70 p-3 text-xs">
						<h3 class="mb-2 font-semibold text-muted-foreground">{section.title}</h3>
						<dl>
							{#each section.rows as row}
								<div class="grid grid-cols-[7rem_minmax(0,1fr)] gap-2 border-b py-1.5 last:border-b-0">
									<dt class="min-w-0 break-words text-muted-foreground">{row.label}</dt>
									<dd class="break-words font-semibold">{row.value}</dd>
								</div>
							{/each}
						</dl>
					</section>
				{/each}
				<section class="@container rounded-md border bg-background/30 p-3">
					<div class="mb-2 text-xs font-semibold uppercase text-muted-foreground">Metadata</div>
					<div class="grid gap-3 @md:grid-cols-2">
						<div class="rounded-md border bg-background/70 p-3">
							<div class="mb-2 text-xs font-semibold text-muted-foreground">Identity</div>
							<div class="grid text-xs">
								{#each curatedMetadata.identity as row (row.label)}
									<div class="grid grid-cols-[7rem_minmax(0,1fr)] gap-2 border-b py-1.5 last:border-b-0">
										<div class="text-muted-foreground">{row.label}</div>
										<div class="break-words font-semibold">{row.value}</div>
									</div>
								{/each}
							</div>
						</div>
						<div class="rounded-md border bg-background/70 p-3">
							<div class="mb-2 text-xs font-semibold text-muted-foreground">Lifecycle</div>
							<div class="grid text-xs">
								{#each curatedMetadata.lifecycle as row (row.label)}
									<div class="grid grid-cols-[7rem_minmax(0,1fr)] gap-2 border-b py-1.5 last:border-b-0">
										<div class="text-muted-foreground">{row.label}</div>
										<div class="break-words font-semibold">
											{#if (row.label === "Created" || row.label === "Deletion") && row.value !== "not scheduled"}
												<time datetime={row.value} title={formatFullTimestamp(row.value)}>
													{formatFullTimestamp(row.value)}
												</time>
											{:else if row.label === "Deletion" && row.value === "not scheduled"}
												<Badge
													variant={toneBadgeVariant("success")}
													class={compactToneBadgeClass("success")}
												>
													{row.value}
												</Badge>
											{:else}
												{row.value}
											{/if}
										</div>
									</div>
								{/each}
							</div>
						</div>
						<div class="rounded-md border bg-background/70 p-3">
							<div class="mb-2 text-xs font-semibold text-muted-foreground">Naming</div>
							<div class="grid text-xs">
								{#each curatedMetadata.naming as row (row.label)}
									<div class="grid grid-cols-[7rem_minmax(0,1fr)] gap-2 border-b py-1.5 last:border-b-0">
										<div class="text-muted-foreground">{row.label}</div>
										<div class="break-words font-semibold">{row.value}</div>
									</div>
								{/each}
							</div>
						</div>
						<div class="rounded-md border bg-background/70 p-3">
							<div class="mb-2 text-xs font-semibold text-muted-foreground">Ownership</div>
							{#if curatedMetadata.ownership.length === 0}
								<div class="text-xs text-muted-foreground">None detected</div>
							{:else}
								<div class="grid text-xs">
							{#each curatedMetadata.ownership as row (row.label)}
								<div class="grid grid-cols-[7rem_minmax(0,1fr)] gap-2 border-b py-1.5 last:border-b-0">
									<div class="text-muted-foreground">{row.label}</div>
									<div class="break-words font-semibold">
										{#if row.label === "Helm" && onOpenHelmRelease}
											<Button
												type="button"
												variant="outline"
												size="sm"
												onclick={() => onOpenHelmRelease?.(row.value, detailResource.namespace, detailResource.cluster)}
											>
												<ExternalLink data-icon="inline-start" />
												{row.value}
											</Button>
										{:else}
											{row.value}
										{/if}
									</div>
								</div>
							{/each}
								</div>
							{/if}
						</div>
						<div class="rounded-md border bg-background/70 p-3">
							<div class="mb-2 text-xs font-semibold text-muted-foreground">Labels</div>
							{#if curatedMetadata.labels.length === 0}
								<div class="text-xs text-muted-foreground">None</div>
							{:else}
								<div class="flex w-full min-w-0 flex-col items-start gap-1.5">
									{#each visibleMetadataLabels.badges as item (item.key)}
										<Badge
											variant="outline"
											class="h-auto min-h-6 min-w-0 max-w-full justify-start overflow-hidden rounded-sm px-2 py-1 text-left text-[0.6875rem] leading-snug whitespace-nowrap shadow-none"
											style={metadataBadgeStyle(item.key)}
											title={item.value}
										>
											<span class="shrink-0 font-semibold">{item.key}</span>
											<span class="shrink-0 opacity-75">=</span>
											<span class="min-w-0 flex-1 truncate" aria-label={`${item.key} value`}>
												{item.value}
											</span>
										</Badge>
									{/each}
								</div>
								{#if visibleMetadataLabels.hiddenCount > 0 || metadataLabelsExpanded}
									<Button
										type="button"
										variant="ghost"
										size="sm"
										class="mt-2 h-7 px-2 text-xs"
										onclick={() => (metadataLabelsExpanded = !metadataLabelsExpanded)}
									>
										{#if metadataLabelsExpanded}
											Show less
										{:else}
											Show {visibleMetadataLabels.hiddenCount} more
										{/if}
									</Button>
								{/if}
							{/if}
						</div>
						<div class="rounded-md border bg-background/70 p-3">
							<div class="mb-2 text-xs font-semibold text-muted-foreground">Annotations and Management</div>
							<div class="grid text-xs">
								<div class="grid grid-cols-[7rem_minmax(0,1fr)] gap-2 border-b py-1.5">
									<div class="text-muted-foreground">Annotations</div>
									<div class="break-words font-semibold">{curatedMetadata.annotationCount}</div>
								</div>
								{#each curatedMetadata.management as row (row.label)}
									<div class="grid grid-cols-[7rem_minmax(0,1fr)] gap-2 border-b py-1.5 last:border-b-0">
										<div class="text-muted-foreground">{row.label}</div>
										<div class="break-words font-semibold">{row.value}</div>
									</div>
								{/each}
							</div>
							{#if visibleMetadataAnnotations.badges.length > 0}
								<div class="mt-2 flex w-full min-w-0 flex-col items-start gap-1.5">
									{#each visibleMetadataAnnotations.badges as item (item.key)}
										<Badge
											variant="outline"
											class="h-auto min-h-6 min-w-0 max-w-full justify-start overflow-hidden rounded-sm px-2 py-1 text-left text-[0.6875rem] leading-snug whitespace-nowrap shadow-none"
											style={metadataBadgeStyle(item.key)}
											title={item.value}
										>
											<span class="shrink-0 font-semibold">{item.key}</span>
											<span class="shrink-0 opacity-75">=</span>
											<span class="min-w-0 flex-1 truncate" aria-label={`${item.key} value`}>
												{item.value}
											</span>
										</Badge>
									{/each}
								</div>
								{#if visibleMetadataAnnotations.hiddenCount > 0 || metadataAnnotationsExpanded}
									<Button
										type="button"
										variant="ghost"
										size="sm"
										class="mt-2 h-7 px-2 text-xs"
										onclick={() => (metadataAnnotationsExpanded = !metadataAnnotationsExpanded)}
									>
										{#if metadataAnnotationsExpanded}
											Show less
										{:else}
											Show {visibleMetadataAnnotations.hiddenCount} more
										{/if}
									</Button>
								{/if}
							{/if}
							{#if curatedMetadata.annotationCount > curatedMetadata.annotations.length}
								<div class="mt-2 text-[0.6875rem] text-muted-foreground">
									{curatedMetadata.annotationCount - curatedMetadata.annotations.length} long or structured
									annotation{curatedMetadata.annotationCount - curatedMetadata.annotations.length === 1 ? "" : "s"}
									in Advanced metadata.
								</div>
							{/if}
						</div>
					</div>
				</section>
				{#if containerRows.length > 0}
					<section class="flex flex-col gap-2">
						<div class="text-xs font-semibold uppercase text-muted-foreground">Containers</div>
						<div class="overflow-hidden rounded-md border bg-background/80">
							<Table>
								<TableHeader>
									<TableRow>
										<TableHead>Container</TableHead>
										<TableHead>Ready</TableHead>
										<TableHead>Restarts</TableHead>
									<TableHead>State</TableHead>
									<TableHead>Last finished</TableHead>
									</TableRow>
								</TableHeader>
								<TableBody>
									{#each containerRows as container (`${container.type}:${container.name}`)}
										{@const tone = containerTone(container)}
										<TableRow>
											<TableCell>{container.name}</TableCell>
											<TableCell>
												<Badge
													variant={toneBadgeVariant(tone)}
													class={compactToneBadgeClass(tone)}
												>
													{containerReadyLabel(container)}
												</Badge>
											</TableCell>
											<TableCell>
												<Badge
													variant={toneBadgeVariant(restartsTone(container.restartCount))}
													class={compactToneBadgeClass(restartsTone(container.restartCount))}
												>
													{container.restartCount}
												</Badge>
											</TableCell>
								<TableCell class="max-w-72 whitespace-normal break-words">
									{containerStateLabel(container)}
								</TableCell>
											<TableCell class="whitespace-nowrap">
												{#if container.lastFinishedAt}
													<time
														datetime={container.lastFinishedAt}
														title={formatFullTimestamp(container.lastFinishedAt)}
													>
														{formatFullTimestamp(container.lastFinishedAt)}
													</time>
												{:else}
													-
												{/if}
											</TableCell>
										</TableRow>
									{/each}
								</TableBody>
							</Table>
						</div>
					</section>
				{/if}
				<details bind:open={advancedMetadataOpen} class="rounded-md border bg-background/30">
					<summary class="cursor-pointer px-3 py-2 text-xs font-semibold uppercase text-muted-foreground">
						Advanced metadata
					</summary>
					{#if advancedMetadataOpen}<div class="overflow-hidden border-t bg-background/80">
						<Table>
							<TableHeader>
								<TableRow>
									<TableHead>Metadata</TableHead>
									<TableHead>Value</TableHead>
								</TableRow>
							</TableHeader>
							<TableBody>
								{#each metadataRows as row (row.key)}
									<TableRow>
										<TableCell>{row.key}</TableCell>
										<TableCell>
											<pre class="whitespace-pre-wrap break-words font-mono">{row.value}</pre>
										</TableCell>
									</TableRow>
								{/each}
							</TableBody>
						</Table>
					</div>
					{/if}
				</details>
				{#if statusDetails.rows.length > 0}
					<section class="flex flex-col gap-2">
						<div class="text-xs font-semibold uppercase text-muted-foreground">Status details</div>
						<div class="overflow-hidden rounded-md border bg-background/80">
							<Table>
								<TableHeader>
									<TableRow>
										<TableHead>Status</TableHead>
										<TableHead>Value</TableHead>
									</TableRow>
								</TableHeader>
								<TableBody>
									{#each statusDetails.rows as row (row.key)}
										<TableRow>
											<TableCell>{row.key}</TableCell>
											<TableCell>
												<pre class="whitespace-pre-wrap break-words font-mono">{row.value}</pre>
											</TableCell>
										</TableRow>
									{/each}
								</TableBody>
							</Table>
						</div>
					</section>
				{/if}
				{#if statusDetails.raw}
					<details
						class="rounded-md border bg-background/30"
						open={rawStatusKey === resourceKey}
						ontoggle={(event) => { rawStatusKey = event.currentTarget.open ? resourceKey : null; }}
					>
						<summary class="cursor-pointer px-3 py-2 text-xs font-semibold uppercase text-muted-foreground">
							Raw Pod status
						</summary>
						{#if rawStatusKey === resourceKey}
							<pre class="whitespace-pre-wrap break-all border-t bg-background/80 p-3 font-mono text-xs">{JSON.stringify(statusDetails.raw, null, 2)}</pre>
						{/if}
					</details>
				{/if}
			</div>
		{/if}
	</TabsContent>
