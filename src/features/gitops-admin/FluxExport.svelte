<script lang="ts">
	import { Download } from "lucide-svelte";
	import { Button, Field, FieldLabel, Input } from "@/components/ui/svelte";
	import type { AreaConnection } from "@/lib/area-props";
	import { messageFromError } from "@/lib/error-redaction";
	import type { FluxAdminExport, FluxExportPurpose } from "@/lib/gitops-admin-types";
	import { exportFluxAdministration } from "@/lib/tauri-gitops-admin";
	import { downloadFile, downloadName, PURPOSES } from "./flux-export";

	let { client, context, kubeconfigEnvVar }: AreaConnection = $props();

	const id = $props.id();
	let version = $state("");
	let busy = $state<FluxExportPurpose | null>(null);
	let error = $state<string | null>(null);
	let result = $state.raw<FluxAdminExport | null>(null);

	async function prepare(purpose: FluxExportPurpose) {
		if (busy) return;
		const wanted = version.trim();
		result = null;
		error = purpose === "upgrade" && !wanted ? "Enter the Flux version to move to." : null;
		if (error) return;
		busy = purpose;
		try {
			result = await exportFluxAdministration(client, { clusterContext: context, purpose, kubeconfigEnvVar, ...(wanted && { version: wanted }) });
		} catch (cause) {
			error = messageFromError(cause);
		} finally {
			busy = null;
		}
	}

	function save(path: string, content: string) {
		if (!result) return;
		try {
			downloadFile(downloadName(path, result.files), content);
			error = null;
		} catch {
			error = `${path} could not be downloaded.`;
		}
	}
</script>

<div class="flex min-w-0 flex-col gap-2">
	<h4 class="font-medium">Prepare a Flux change</h4>
	<p class="text-muted-foreground">Writes files for the repository that owns the Flux installation. KubeCove does not apply or push them.</p>
	<div class="flex flex-wrap items-end gap-2">
		<Field class="w-40">
			<FieldLabel for={`${id}-version`}>Flux version</FieldLabel>
			<Input id={`${id}-version`} autocomplete="off" spellcheck={false} bind:value={version} />
		</Field>
		{#each PURPOSES as purpose (purpose)}
			<Button type="button" variant="outline" size="sm" disabled={busy !== null} onclick={() => void prepare(purpose)}>
				{busy === purpose ? "Preparing" : `Prepare ${purpose} files`}
			</Button>
		{/each}
	</div>
	{#if error}<p role="alert" class="wrap-anywhere text-destructive">{error}</p>{/if}
	{#if result}
		<div role="group" aria-label="Files for the owning repository" class="flex min-w-0 flex-col gap-3 rounded-md border bg-background/70 p-3">
			<div class="min-w-0">
				<h5 class="font-medium">Files for the owning repository</h5>
				<p class="wrap-anywhere font-mono">{result.repository ?? "KubeCove could not tell which repository owns this installation."}</p>
			</div>
			{#if result.notices.length}
				<ul class="flex flex-col gap-1 rounded-md border border-amber-500/35 bg-amber-500/5 p-2">
					{#each result.notices as notice, index (index)}<li class="wrap-anywhere">{notice}</li>{/each}
				</ul>
			{/if}
			{#each result.files as { path, content } (path)}
				<div class="min-w-0">
					<div class="flex flex-wrap items-center justify-between gap-2">
						<span class="min-w-0 wrap-anywhere font-mono font-medium">{path}</span>
						<Button type="button" variant="outline" size="sm" aria-label={`Download ${path}`} onclick={() => save(path, content)}><Download data-icon="inline-start" />Download</Button>
					</div>
					<!-- svelte-ignore a11y_no_noninteractive_tabindex -- A long file scrolls, so the keyboard has to reach it. -->
					<pre tabindex="0" class="mt-1 max-h-80 overflow-auto rounded-md border bg-muted/15 p-2 font-mono leading-5 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring" aria-label={`Content of ${path}`}>{content}</pre>
				</div>
			{/each}
			{#if result.steps.length}
				<ol class="list-decimal space-y-1 pl-4">
					{#each result.steps as step, index (index)}<li class="wrap-anywhere">{step}</li>{/each}
				</ol>
			{/if}
		</div>
	{/if}
</div>
