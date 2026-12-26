<script lang="ts">
	import { Download, File, Folder, FolderUp } from "lucide-svelte";
	import TimestampText from "@/components/TimestampText.svelte";
	import { Button } from "@/components/ui/svelte";
	import type { ContainerFileEntry, ContainerFilesListing } from "@/lib/container-files-types";
	import { canDownload, childPath, formatSize, kindLabel } from "./container-files-model";

	let { listing, busy, disabled, onOpen, onDownload }: {
		listing: ContainerFilesListing;
		/** Another directory is being read. */
		busy: boolean;
		/** A transfer runs, so no other can be reviewed. */
		disabled: boolean;
		onOpen: (path: string) => void;
		onDownload: (path: string, entry: ContainerFileEntry) => void;
	} = $props();

	const cell = "px-2 py-1 align-middle";
</script>

<!-- A directory can hold 2,000 entries, so the list scrolls on its own. -->
<!-- svelte-ignore a11y_no_noninteractive_tabindex -->
<div data-container-files class="max-h-80 overflow-auto rounded-md border focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-ring" role="group" aria-label="Directory" tabindex="0">
	<table class="w-full text-left" aria-label={`Files in ${listing.path}`} aria-busy={busy}>
		<thead class="sticky top-0 z-10 bg-surface-2 text-muted-foreground">
			<tr>
				<th scope="col" class={[cell, "font-medium"]}>Name</th>
				<th scope="col" class={[cell, "font-medium"]}>Type</th>
				<th scope="col" class={[cell, "text-right font-medium"]}>Size</th>
				<th scope="col" class={[cell, "hidden font-medium @md:table-cell"]}>Modified</th>
				<th scope="col" class={cell}><span class="sr-only">Actions</span></th>
			</tr>
		</thead>
		<tbody>
			{#if listing.parent !== undefined}
				{@const parent = listing.parent}
				<tr class="border-t" data-parent>
					<td class={cell} colspan="5">
						<Button type="button" variant="ghost" size="xs" class="text-xs" aria-label=".." title={`Open ${parent}`} onclick={() => onOpen(parent)}><FolderUp data-icon="inline-start" />..</Button>
					</td>
				</tr>
			{/if}
			{#each listing.entries as entry (entry.name)}
				{@const path = childPath(listing.path, entry.name)}
				<tr class="border-t">
					<th scope="row" class={[cell, "min-w-32 font-normal wrap-anywhere"]}>
						{#if entry.kind === "directory"}
							<Button type="button" variant="ghost" size="xs" class="h-auto min-h-6 max-w-full text-xs justify-start text-left whitespace-normal wrap-anywhere" onclick={() => onOpen(path)}><Folder data-icon="inline-start" />{entry.name}</Button>
						{:else}
							<span class="inline-flex min-h-6 items-center gap-1 px-2"><File class="size-3 shrink-0 text-muted-foreground" /><span class="wrap-anywhere">{entry.name}</span></span>
						{/if}
					</th>
					<td class={[cell, "whitespace-nowrap text-muted-foreground"]}>{kindLabel(entry.kind)}</td>
					<td class={[cell, "text-right whitespace-nowrap tabular-nums"]}>{entry.size === undefined ? "" : formatSize(entry.size)}</td>
					<td class={[cell, "hidden whitespace-nowrap text-muted-foreground @md:table-cell"]}>
						{#if entry.modifiedAt}<TimestampText value={entry.modifiedAt} />{/if}
					</td>
					<td class={[cell, "text-right"]}>
						{#if canDownload(entry)}
							<Button type="button" variant="ghost" size="icon-xs" aria-label={`Download ${entry.name}`} title={`Download ${entry.name}`} {disabled} onclick={() => onDownload(path, entry)}><Download /></Button>
						{/if}
					</td>
				</tr>
			{/each}
		</tbody>
	</table>
	{#if listing.entries.length === 0}
		<p class="border-t p-3 text-muted-foreground">This directory is empty</p>
	{/if}
</div>
{#if listing.truncated}<p>Only the first 2,000 entries are shown</p>{/if}
{#if listing.note}<p class="text-muted-foreground">{listing.note}</p>{/if}
