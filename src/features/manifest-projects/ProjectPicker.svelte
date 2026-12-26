<script lang="ts">
	import { FileText, FolderOpen } from "lucide-svelte";
	import { Input, Button, Empty, EmptyDescription, EmptyHeader, EmptyTitle } from "@/components/ui/svelte";
	import { MANIFEST_PROJECT_MAX_BYTES, MANIFEST_PROJECT_MAX_FILE_BYTES, MANIFEST_PROJECT_MAX_FILES, type ManifestProjectFiles } from "@/lib/manifest-projects-types";
	import { type PickedFile, readPickedProject, SelectionError } from "./project-files";

	let { onOpen }: { onOpen: (project: ManifestProjectFiles, picked: readonly PickedFile[]) => void } = $props();

	let folderInput: HTMLInputElement;
	let filesInput: HTMLInputElement;
	let reading = $state(false);
	let error = $state<string | null>(null);

	async function read(input: HTMLInputElement) {
		const picked = [...(input.files ?? [])];
		// The same selection has to raise another change event.
		input.value = "";
		if (picked.length === 0) return;
		reading = true;
		error = null;
		try {
			const project = await readPickedProject(picked);
			if (project.files.length === 0) error = "This selection has no file that KubeCove reads.";
			else onOpen(project, picked);
		} catch (cause) {
			error = cause instanceof SelectionError ? cause.message : "The selection could not be read.";
		} finally {
			reading = false;
		}
	}
</script>

<Empty class="min-h-52 border border-dashed bg-surface-1/50">
	<EmptyHeader>
		<EmptyTitle>Open a manifest project</EmptyTitle>
		<EmptyDescription>
			Preview local manifests, Kustomize overlays and chart values before a cluster sees them. The files go only to your KubeCove backend.
		</EmptyDescription>
	</EmptyHeader>
	<div class="flex flex-wrap justify-center gap-2">
		<Button type="button" disabled={reading} onclick={() => folderInput.click()}><FolderOpen data-icon="inline-start" />Open folder</Button>
		<Button type="button" variant="outline" disabled={reading} onclick={() => filesInput.click()}><FileText data-icon="inline-start" />Open files</Button>
	</div>
	<Input {@attach (node: HTMLInputElement) => { folderInput = node; }} type="file" webkitdirectory multiple hidden class="hidden" aria-label="Project folder" onchange={() => void read(folderInput)} />
	<Input {@attach (node: HTMLInputElement) => { filesInput = node; }} type="file" multiple hidden class="hidden" aria-label="Project files to open" onchange={() => void read(filesInput)} />
	{#if reading}<p role="status" class="text-xs text-muted-foreground">Reading files</p>{/if}
	{#if error}<p role="alert" class="wrap-anywhere text-xs text-destructive">{error}</p>{/if}
	<p class="text-xs text-muted-foreground">
		Up to {MANIFEST_PROJECT_MAX_FILES} files, {MANIFEST_PROJECT_MAX_FILE_BYTES / 1024} KiB per file and {MANIFEST_PROJECT_MAX_BYTES / 1024} KiB in total.
	</p>
</Empty>
