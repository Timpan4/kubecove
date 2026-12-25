<script lang="ts">
	import { FolderOpen } from "lucide-svelte";
	import { untrack } from "svelte";
	import AreaPage from "@/components/AreaPage.svelte";
	import FriendlyError from "@/components/FriendlyError.svelte";
	import {
		Button, Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle, Input, Select, SelectContent, SelectGroup, SelectItem, SelectTrigger, SelectValue,
	} from "@/components/ui/svelte";
	import { createPlanSession, PlanDialog, PlanRunNotice } from "@/features/plans";
	import type { AreaPageProps } from "@/lib/area-props";
	import { loadingDelay } from "@/lib/loading-delay.svelte";
	import type { ManifestComparison, ManifestLiveComparison, ManifestProjectInspection } from "@/lib/manifest-projects-types";
	import type { PlanObjectRef } from "@/lib/plans-types";
	import { settingsStore } from "@/lib/settings-store";
	import { compareManifestEntries, compareManifestWithLive, inspectManifestProject, isAppError } from "@/lib/tauri";
	import { previewPlan } from "@/lib/tauri-plans";
	import ClusterComparison from "./ClusterComparison.svelte";
	import { concealValue } from "./conceal";
	import EntryComparison from "./EntryComparison.svelte";
	import FilesNotice from "./FilesNotice.svelte";
	import { FilesReader } from "./files-reader.svelte";
	import { LatestRead } from "./latest-read.svelte";
	import { type CompareOption, compareChoices, DRAFT_NOTICE, entryKey, entryLabel, planBlocker, plural } from "./manifest-model";
	import ProjectDiagnostics from "./ProjectDiagnostics.svelte";
	import ProjectPicker from "./ProjectPicker.svelte";
	import ProjectTree from "./ProjectTree.svelte";
	import { manifestProject } from "./project-store.svelte";
	import ReloadFiles from "./ReloadFiles.svelte";
	import RenderedObjects from "./RenderedObjects.svelte";
	import SourcePane from "./SourcePane.svelte";

	let { client, context, ready, kubeconfigEnvVar }: AreaPageProps = $props();

	const project = $derived(manifestProject.project);
	const unpreviewed = $derived(manifestProject.edits.size > 0);
	const yamlEncoding = $derived($settingsStore.yamlEncodingDefault);
	const inspected = new LatestRead<ManifestProjectInspection>();
	const compared = new LatestRead<ManifestComparison>();
	const live = new LatestRead<ManifestLiveComparison>();
	let liveObject = $state.raw<PlanObjectRef | null>(null);
	let confirmClose = $state(false);
	const inspection = $derived(inspected.value);
	const reader = new FilesReader();
	const loading = loadingDelay(() => inspected.pending);

	const session = untrack(() => createPlanSession({ client, onFinished: closeLive }));
	$effect(() => {
		untrack(() => void session.reconnect((run) => run.kind === "manifests" && run.clusterContext === context));
		return () => session.reset();
	});

	function closeLive() {
		live.reset();
		liveObject = null;
	}

	/** `checkSchemas` can download, so it runs only for the button. */
	function inspect(checkSchemas = false) {
		if (!project) return;
		const { files, entry } = project;
		const request = { files: [...files], yamlEncoding, ...(checkSchemas && { checkSchemas }) };
		void inspected.run(async () => {
			try {
				return await inspectManifestProject(client, { ...request, ...(entry && { entry }) });
			} catch (cause) {
				// A draft can remove the selected entry. The first one is better than a page without a way back.
				if (!entry || !isAppError(cause) || cause.kind !== "validation") throw cause;
				return inspectManifestProject(client, request);
			}
		}, true);
	}

	$effect(() => {
		void [project, yamlEncoding];
		untrack(() => {
			compared.reset();
			closeLive();
			if (project) inspect();
			else inspected.reset();
		});
	});

	function compare(left: CompareOption, right: CompareOption) {
		if (!project) return;
		const files = [...project.files];
		void compared.run(async () => {
			const result = await compareManifestEntries(client, { files, left: left.source, right: right.source, yamlEncoding });
			return { ...result, values: result.values.map(concealValue) };
		});
	}

	const namespace = $derived(manifestProject.defaultNamespace.trim());
	$effect(() => {
		// Admission answered for the other namespace.
		void namespace;
		untrack(closeLive);
	});

	function compareLive(object: PlanObjectRef) {
		const entry = inspection?.selected;
		if (!project || !entry) return;
		liveObject = object;
		const files = [...project.files];
		void live.run(() => compareManifestWithLive(client, {
			clusterContext: context, files, entry, object, yamlEncoding, kubeconfigEnvVar, ...(namespace && { defaultNamespace: namespace }),
		}));
	}

	$effect(() => {
		// A review is for the context that it was started for.
		void context;
		return () => reader.stop();
	});

	/** Opens the review only when the files on disk are still the previewed ones. */
	async function reviewPlan() {
		if (planBlocked || !(await reader.read())) return;
		const entry = inspection?.selected;
		if (!project || !entry || planBlocked) return;
		const files = [...project.files];
		void session.review((onFailure) => previewPlan(client, {
			clusterContext: context, onFailure, yamlEncoding, kubeconfigEnvVar,
			intent: { source: "manifests", files, ...(entry.kind === "kustomize" && { kustomizeEntry: entry.path }), ...(namespace && { defaultNamespace: namespace }) },
		}));
	}

	const busy = $derived(inspected.pending ? "Wait for the preview." : null);
	const connection = $derived(ready ? null : "The workspace connection is not ready.");
	const planBlocked = $derived(busy ?? planBlocker(inspection, unpreviewed) ?? connection);
	const compareBlocked = $derived(unpreviewed ? DRAFT_NOTICE : busy);
	const choices = $derived(inspection && compareChoices(inspection));
	const selectedKey = $derived(project?.entry ?? inspection?.selected);

	function requestClose() {
		if (manifestProject.anyChanged) confirmClose = true;
		else manifestProject.close();
	}
</script>

<AreaPage icon={FolderOpen} title="Manifests" {context}>
	{#snippet actions()}
		{#if project}
			<span class="min-w-0 text-xs text-muted-foreground wrap-anywhere">{project.label}, {plural(project.files.length, "file")}</span>
			<ReloadFiles picked={project.picked} disabled={reader.reading} onPick={(picked) => void reader.reload(picked)} />
			<Button type="button" variant="ghost" size="sm" onclick={requestClose}>Close project</Button>
		{/if}
	{/snippet}
	<PlanRunNotice {session} />
	{#if !project}
		<ProjectPicker onOpen={(opened, picked) => manifestProject.open(opened, picked)} />
	{:else}
		<div class="flex flex-wrap items-end gap-3 text-xs">
			{#if inspection?.entries.length}
				<div class="flex min-w-0 flex-col gap-1">
					<span class="text-muted-foreground">Entry</span>
					<Select value={selectedKey ? entryKey(selectedKey) : ""} items={inspection.entries.map((entry) => ({ value: entryKey(entry), label: entryLabel(entry) }))}
						onValueChange={(key: string) => {
							const entry = inspection.entries.find((candidate) => entryKey(candidate) === key);
							if (entry) manifestProject.selectEntry({ kind: entry.kind, path: entry.path });
						}}>
						<SelectTrigger ariaLabel="Entry" class="w-80 max-w-full"><SelectValue placeholder="Choose an entry" /></SelectTrigger>
						<SelectContent><SelectGroup>
							{#each inspection.entries as entry (entryKey(entry))}<SelectItem value={entryKey(entry)} label={entryLabel(entry)}>{entryLabel(entry)}</SelectItem>{/each}
						</SelectGroup></SelectContent>
					</Select>
				</div>
			{/if}
			<label class="flex min-w-0 flex-col gap-1"><span class="text-muted-foreground">Default namespace</span>
				<Input class="w-44" placeholder="Not set" autocomplete="off" spellcheck={false} bind:value={manifestProject.defaultNamespace} />
			</label>
			<Button type="button" variant="outline" disabled={compareBlocked !== null || !inspection?.objects.length} title="Can download missing schemas." onclick={() => inspect(true)}>Check schemas</Button>
			<Button type="button" disabled={planBlocked !== null || reader.reading} aria-describedby="manifest-plan-blocked" onclick={reviewPlan}>Review plan</Button>
		</div>
		<div class="flex flex-col gap-1 text-xs text-muted-foreground">
			<p id="manifest-plan-blocked" data-plan-blocked>{planBlocked ? `Review plan is off. ${planBlocked}` : `Review plan reads the files again and checks every object in ${context} before anything changes.`}</p>
			{#if inspection}
				<p data-schema-state={inspection.schemas.state} class="wrap-anywhere">
					{#if inspection.schemas.state === "notRequested"}Schemas are not checked. Check schemas can download missing schemas.
					{:else if inspection.schemas.state === "checked"}Every object was checked against a known schema.
					{:else}{inspection.schemas.state === "partial" ? "Schemas checked in part." : "Schemas not checked."} {inspection.schemas.reason ?? ""}{/if}
				</p>
			{/if}
			{#if loading.shown}<p role="status">Rendering the project</p>{/if}
		</div>
		{#if manifestProject.notice}<FilesNotice notice={manifestProject.notice} />{/if}
		{#if inspected.error}
			<FriendlyError error={inspected.error} context={{ fallbackTitle: "Could not preview this project" }} />
			<Button type="button" variant="outline" size="sm" class="self-start" onclick={() => inspect()}>Try again</Button>
		{/if}
		<div class="@container">
			<div class="grid items-start gap-4 @min-[60rem]:grid-cols-[18rem_minmax(0,1fr)]" aria-busy={inspected.pending}>
				<ProjectTree {project} diagnostics={inspection?.diagnostics ?? []} />
				<div class="flex min-w-0 flex-col gap-4">
					{#if manifestProject.source}<SourcePane location={manifestProject.source} {inspection} pending={inspected.pending} />{/if}
					{#if inspection}
						{#if inspection.entries.length === 0}
							<p class="text-xs text-muted-foreground">This project has no manifest, kustomization or chart.</p>
						{/if}
						{#key inspection}
							<ProjectDiagnostics diagnostics={inspection.diagnostics} />
							<RenderedObjects {inspection} compareBlocked={compareBlocked ?? connection} onCompare={({ object }) => compareLive(object)} />
						{/key}
						{#if liveObject}
							{@const object = liveObject}
							<ClusterComparison {object} {context} read={live} onAgain={() => compareLive(object)} onClose={closeLive} />
						{/if}
						{#if choices?.options.length}
							{#key choices.left.key}<EntryComparison {choices} read={compared} blocked={compareBlocked} onCompare={compare} onReset={() => compared.reset()} />{/key}
						{/if}
					{/if}
				</div>
			</div>
		</div>
	{/if}
</AreaPage>

<PlanDialog {session} subject="manifests" />

{#if confirmClose}
	<Dialog open onOpenChange={(open: boolean) => { if (!open) confirmClose = false; }}>
		<DialogContent>
			<DialogHeader>
				<DialogTitle>Close this project?</DialogTitle>
				<DialogDescription>Its draft edits are only in KubeCove and will be lost. Your files on disk do not change.</DialogDescription>
			</DialogHeader>
			<div class="flex flex-wrap justify-end gap-2">
				<Button type="button" variant="outline" onclick={() => (confirmClose = false)}>Keep project</Button>
				<Button type="button" variant="destructive" onclick={() => { confirmClose = false; manifestProject.close(); }}>Close and discard</Button>
			</div>
		</DialogContent>
	</Dialog>
{/if}
