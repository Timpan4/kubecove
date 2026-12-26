<script lang="ts">
	import { X } from "lucide-svelte";
	import AreaSection from "@/components/AreaSection.svelte";
	import { Button } from "@/components/ui/svelte";
	import type { ManifestProjectInspection } from "@/lib/manifest-projects-types";
	import { conceal } from "./conceal";
	import { fileReader } from "./manifest-model";
	import { manifestProject, type SourceLocation } from "./project-store.svelte";
	import SourceEditor from "./SourceEditor.svelte";

	let { location, inspection, pending }: { location: SourceLocation; inspection: ManifestProjectInspection | null; pending: boolean } = $props();

	const { path } = $derived(location);
	const file = $derived(inspection?.files.find((candidate) => candidate.path === path));
	const readers = $derived((file?.usedBy ?? []).map((use) => fileReader(use, inspection?.entries ?? [])));
	const text = $derived(manifestProject.text(path));
	const shown = $derived(location.revealed || manifestProject.changed(path));
	/** Without a preview, only the name says whether this is a values file. */
	const waiting = $derived(!shown && !inspection && pending);
	const concealed = $derived.by(() => {
		const result = shown ? null : conceal(path, text, file?.role);
		return result?.hidden ? result : null;
	});
	let error = $state<string | null>(null);
	let root: HTMLDivElement;

	$effect(() => {
		// Each jump is a new location. The pane can be above the row that was pressed.
		if (location) root.scrollIntoView({ block: "nearest" });
	});
	$effect(() => {
		if (path) error = null;
	});
</script>

<div bind:this={root}>
	<AreaSection title="Source">
		<div class="flex flex-wrap items-center gap-2">
			<span class="min-w-0 flex-1 font-mono wrap-anywhere">{path}</span>
			{#if manifestProject.changed(path)}
				<Button type="button" variant="ghost" size="sm" onclick={() => manifestProject.discard(path)}>Discard edit</Button>
			{/if}
			{#if concealed && !waiting}
				<Button type="button" variant="outline" size="sm" onclick={() => manifestProject.reveal()}>Show values and edit</Button>
			{/if}
			<Button type="button" size="sm" disabled={manifestProject.edits.size === 0} onclick={() => (error = manifestProject.commit())}>Preview draft</Button>
			<Button type="button" variant="ghost" size="icon-sm" aria-label="Close source" onclick={() => manifestProject.show(null)}><X /></Button>
		</div>
		{#if readers.length}
			<ul class="flex flex-wrap gap-x-3 gap-y-0.5 text-muted-foreground" aria-label="Read by">
				{#each readers as reader (reader)}<li class="wrap-anywhere">Read by: {reader}</li>{/each}
			</ul>
		{/if}
		{#if waiting}
			<p role="status" class="text-muted-foreground">Wait for the preview.</p>
		{:else if concealed && concealed.text === null}
			<p class="text-muted-foreground">This file can hold secret values, so its content is not shown.</p>
		{:else if concealed}
			<p class="text-muted-foreground">Secret values are hidden.</p>
			{#key path}<SourceEditor {path} text={concealed.text ?? ""} {location} />{/key}
		{:else}
			{#key path}<SourceEditor {path} {text} {location} onEdit={(next) => manifestProject.edit(path, next)} />{/key}
		{/if}
		{#if error}<p role="alert" class="text-destructive wrap-anywhere">{error}</p>{/if}
		<p class="text-muted-foreground">Edits stay in this draft. Your files on disk do not change.</p>
	</AreaSection>
</div>
