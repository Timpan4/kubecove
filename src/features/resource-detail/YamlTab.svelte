<script lang="ts">
	import { Pencil, WandSparkles, X } from "lucide-svelte";
	import FriendlyError from "@/components/FriendlyError.svelte";
	import OperationScopeCard from "@/components/OperationScopeCard.svelte";
	import YamlCodeEditor from "@/components/YamlCodeEditor.svelte";
	import {
		Alert,
		AlertDescription,
		AlertTitle,
		Badge,
		Button,
		ScrollArea,
		Select,
		SelectContent,
		SelectGroup,
		SelectItem,
		SelectTrigger,
		SelectValue,
		Spinner,
		Tooltip,
		TooltipContent,
		TooltipTrigger,
	} from "@/components/ui/svelte";
	import { diffLineClassName } from "./yamlTabDiff";
	import { loadingDelay } from "@/lib/loading-delay.svelte";
	import {
		yamlForceConflictsReview,
		yamlForceConflictsSource,
	} from "./yamlApplyModel";

	let {
		yamlQuery,
		resource,
		yamlText,
		yamlApplyTarget,
		yamlAppliedMessage,
		yamlEditing,
		yamlViewMode,
		yamlEncoding,
		yamlLoadingDraft,
		yamlPreparing,
		yamlApplying,
		yamlDraft = $bindable(""),
		yamlApplyDisabledReason,
		yamlLintError,
		yamlLintNotes,
		yamlFormatError,
		yamlPrepareRawError,
		yamlPrepareError,
		yamlApplyRawError,
		yamlApplyError,
		canAllowYamlForceConflicts,
		yamlPreview,
		yamlPreviewForceConflicts,
		yamlForceConflictsEnabled,
		yamlGlobalForceConflicts,
		yamlShowFullDiff = $bindable(false),
		visibleYamlDiffLines,
		hiddenYamlDiffCount,
		yamlLintDiagnostics,
		yamlErrorLensEnabled,
		setYamlViewMode,
		setYamlEncoding,
		resetYamlApply,
		startYamlApplyEdit,
		formatYamlDraft,
		previewYamlApply,
		applyYamlPreview,
		allowYamlForceConflictsForResource,
		kubernetesYamlDiagnostics,
		clearYamlDraftFeedback,
	} = $props();
	const loading = loadingDelay(() => yamlQuery.isPending && !yamlText);
	const draftLoading = loadingDelay(() => yamlLoadingDraft);
</script>

		{#if loading.active}
			{#if loading.shown}
				<div class="flex min-h-32 items-center justify-center gap-2 text-muted-foreground">
					<Spinner />
					<span>Loading YAML</span>
				</div>
			{/if}
		{:else if yamlQuery.isError}
			<FriendlyError
				error={yamlQuery.error}
				context={{
					operation: "yamlLoad",
					target: yamlApplyTarget,
					fallbackTitle: "Failed to load YAML",
				}}
			/>
		{:else}
			<div class="flex min-h-0 flex-1 flex-col gap-3" data-resource-yaml aria-busy={yamlQuery.isPending || yamlQuery.isFetching}>
				<div class="flex shrink-0 flex-col gap-2">
					<div class="flex flex-wrap items-center justify-between gap-2">
						<div class="flex min-w-0 flex-wrap items-center gap-2">
							<Badge variant="outline" class="max-w-full truncate">{yamlApplyTarget}</Badge>
							{#if yamlAppliedMessage}
								<Badge variant="secondary">{yamlAppliedMessage}</Badge>
							{/if}
						</div>
						<div class="flex flex-wrap items-center gap-2">
							<div class="flex items-center gap-1.5">
								<span class="text-[11px] font-medium text-muted-foreground">YAML shape</span>
								<Select
									value={yamlEditing ? "applyClean" : yamlViewMode}
									onValueChange={setYamlViewMode}
									disabled={yamlEditing}
								>
									<SelectTrigger class="h-8 w-36" aria-label="YAML shape">
										<SelectValue>{yamlEditing || yamlViewMode === "applyClean" ? "Apply clean" : "Kubectl view"}</SelectValue>
									</SelectTrigger>
									<SelectContent>
										<SelectGroup>
											<SelectItem value="kubectl" label="Kubectl view">Kubectl view</SelectItem>
											<SelectItem value="applyClean" label="Apply clean">Apply clean</SelectItem>
										</SelectGroup>
									</SelectContent>
								</Select>
							</div>
							<div class="flex items-center gap-1.5">
								<span class="text-[11px] font-medium text-muted-foreground">Encoding</span>
								<Select
									value={yamlEncoding}
									onValueChange={setYamlEncoding}
									disabled={yamlEditing}
								>
									<SelectTrigger class="h-8 w-28" aria-label="YAML encoding">
										<SelectValue>{yamlEncoding === "kyaml" ? "KYAML" : "YAML"}</SelectValue>
									</SelectTrigger>
									<SelectContent>
										<SelectGroup>
											<SelectItem value="yaml" label="YAML">YAML</SelectItem>
											<SelectItem value="kyaml" label="KYAML">KYAML</SelectItem>
										</SelectGroup>
									</SelectContent>
								</Select>
							</div>
							{#if yamlEditing}
								<Button type="button" variant="outline" disabled={yamlApplying} onclick={resetYamlApply}>
									<X data-icon="inline-start" />
									Cancel
								</Button>
							{:else}
								<Button
									type="button"
									variant="secondary"
									disabled={Boolean(yamlApplyDisabledReason) || yamlLoadingDraft}
									onclick={startYamlApplyEdit}
								>
									{#if draftLoading.shown}<Spinner data-icon="inline-start" />{/if}
									<Pencil data-icon="inline-start" />
									Edit YAML
								</Button>
							{/if}
						</div>
					</div>
				{#if yamlEditing}
					<OperationScopeCard
						context={resource.cluster}
						namespace={resource.namespace}
						kind={resource.kind}
						resource={resource.name}
						operationScope="Selected Kubernetes resource YAML"
					/>
					<div class="grid gap-1 rounded-md border bg-background/50 p-3 text-xs sm:grid-cols-2">
						<div>Force-conflicts: {yamlPreview ? yamlPreviewForceConflicts ? "enabled" : "disabled" : yamlForceConflictsEnabled ? "enabled for next dry run" : "disabled"}</div>
						<div>Preference source: {yamlForceConflictsSource(yamlGlobalForceConflicts, yamlForceConflictsEnabled)}</div>
						<p class="text-muted-foreground sm:col-span-2">{yamlForceConflictsReview(yamlPreview ? yamlPreviewForceConflicts : yamlForceConflictsEnabled)}</p>
					</div>
						<div class="flex flex-wrap items-center justify-end gap-2">
							<Button
								type="button"
								variant="outline"
								disabled={yamlLoadingDraft || yamlPreparing || yamlApplying}
								onclick={formatYamlDraft}
							>
								<WandSparkles data-icon="inline-start" />
								Format ({yamlEncoding.toUpperCase()})
							</Button>
							<Button
								type="button"
								variant="secondary"
								disabled={yamlPreparing || yamlApplying || yamlDraft.trim().length === 0}
								onclick={() => void previewYamlApply()}
							>
								{#if yamlPreparing}<Spinner data-icon="inline-start" />{/if}
								Dry run
							</Button>
							{#if !yamlPreview}
								<Tooltip>
									<TooltipTrigger>
										{#snippet child({ props }: { props: Record<string, unknown> })}
											<span {...props} class="inline-flex">
								<Button
									type="button"
									disabled
									aria-describedby="yaml-apply-disabled-tooltip"
									onclick={applyYamlPreview}
								>
									{#if yamlApplying}<Spinner data-icon="inline-start" />{/if}
									Apply
								</Button>
											</span>
										{/snippet}
									</TooltipTrigger>
									<TooltipContent id="yaml-apply-disabled-tooltip">
										Run a dry run before applying.
									</TooltipContent>
								</Tooltip>
							{:else}
								<Button type="button" disabled={yamlApplying} onclick={applyYamlPreview}>
									{#if yamlApplying}<Spinner data-icon="inline-start" />{/if}
									Apply
								</Button>
							{/if}
						</div>
					{/if}
				</div>

				{#if yamlApplyDisabledReason}
					<Alert class="shrink-0">
						<AlertTitle>YAML apply unavailable</AlertTitle>
						<AlertDescription>{yamlApplyDisabledReason}</AlertDescription>
					</Alert>
				{/if}
				{#if yamlLintError}
					<FriendlyError
						error={yamlLintError}
						context={{
							operation: "yamlDryRun",
							target: yamlApplyTarget,
							fallbackTitle: "YAML lint failed",
						}}
					/>
				{:else if yamlLintNotes.length > 0}
					<Alert class="shrink-0">
						<AlertTitle>YAML lint status</AlertTitle>
						<AlertDescription>
							<div class="flex flex-col gap-1">
								{#each yamlLintNotes as note (`${note.severity}:${note.source}:${note.message}`)}
									<span>{note.source}: {note.message}</span>
								{/each}
							</div>
						</AlertDescription>
					</Alert>
				{/if}
				{#if yamlFormatError}
					<FriendlyError
						error={yamlFormatError}
						context={{
							operation: "yamlDryRun",
							target: yamlApplyTarget,
							fallbackTitle: "Format failed",
						}}
					/>
				{/if}
				{#if yamlPrepareError}
					<div class="flex shrink-0 flex-col gap-2">
						<FriendlyError
							error={yamlPrepareRawError ?? yamlPrepareError}
							context={{
								operation: "yamlDryRun",
								target: yamlApplyTarget,
								fallbackTitle: "Dry run failed",
							}}
						/>
						{#if canAllowYamlForceConflicts}
							<div>
								<Button
									type="button"
									variant="destructive"
									size="sm"
									disabled={yamlPreparing || yamlApplying}
									onclick={allowYamlForceConflictsForResource}
								>
									Allow force-conflicts for this resource
								</Button>
							</div>
						{/if}
					</div>
				{/if}
				{#if yamlApplyError}
					<FriendlyError
						error={yamlApplyRawError ?? yamlApplyError}
						context={{
							operation: "yamlApply",
							target: yamlApplyTarget,
							fallbackTitle: "YAML apply failed",
						}}
					/>
				{/if}

				{#if yamlEditing}
					{#if yamlPreview}
						<div class="shrink-0 rounded-md border bg-background/50">
							<div class="flex items-center justify-between gap-2 border-b px-3 py-2">
								<div class="text-xs font-medium">
									Dry-run diff ({yamlShowFullDiff ? "full" : "compact"})
								</div>
								<Button
									type="button"
									variant="ghost"
									size="sm"
									onclick={() => (yamlShowFullDiff = !yamlShowFullDiff)}
								>
									{yamlShowFullDiff ? "Collapse diff" : "Show full diff"}
								</Button>
							</div>
							<ScrollArea class="max-h-72">
								<div class="overflow-x-auto py-1 font-mono text-xs leading-relaxed">
									{#each visibleYamlDiffLines as line, index (`${index}:${line.text}`)}
										<div class={`whitespace-pre px-3 ${diffLineClassName(line.type)}`}>{line.text || " "}</div>
									{/each}
								</div>
							</ScrollArea>
							{#if hiddenYamlDiffCount > 0}
								<div class="border-t px-3 py-2 text-xs text-muted-foreground">
									{hiddenYamlDiffCount} hidden diff lines
								</div>
							{/if}
						</div>
					{/if}
					<!-- Inert while applying, so the applied text stays the text on screen. -->
					<YamlCodeEditor
						bind:value={yamlDraft}
						editable
						fillHeight
						minHeight="260px"
						inert={yamlApplying}
						aria-busy={yamlApplying}
						extraDiagnostics={kubernetesYamlDiagnostics}
						showErrorLens={yamlErrorLensEnabled}
						onChange={clearYamlDraftFeedback}
					/>
					{#if yamlLintDiagnostics.length > 0}
						<div class="shrink-0 rounded-md border bg-background/50">
							<div class="border-b px-3 py-2 text-xs font-medium">YAML diagnostics</div>
							<div class="flex flex-col divide-y">
								{#each yamlLintDiagnostics as diagnostic (`${diagnostic.severity}:${diagnostic.source}:${diagnostic.message}:${diagnostic.fieldPath ?? ""}`)}
									<div class="grid gap-1 px-3 py-2 text-xs sm:grid-cols-[5rem_minmax(0,1fr)]">
										<Badge variant={diagnostic.severity === "error" ? "destructive" : "outline"}>
											{diagnostic.severity}
										</Badge>
										<div class="min-w-0">
											<div class="break-words font-medium">{diagnostic.message}</div>
											<div class="mt-1 break-words text-muted-foreground">
							{diagnostic.source}{diagnostic.fieldPath ? ` - ${diagnostic.fieldPath}` : ""}
											</div>
										</div>
									</div>
								{/each}
							</div>
						</div>
					{/if}
				{:else}
					<YamlCodeEditor value={yamlText} fillHeight minHeight="260px" />
				{/if}
			</div>
		{/if}
