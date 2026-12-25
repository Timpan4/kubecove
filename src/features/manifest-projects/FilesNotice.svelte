<script lang="ts">
	import { nameFiles } from "./project-files";
	import type { FilesNotice } from "./project-store.svelte";

	let { notice }: { notice: FilesNotice } = $props();
</script>

{#if notice.state === "unchanged"}
	<p role="status" data-files-notice="unchanged" class="text-xs text-muted-foreground">The files are the same as in this preview.</p>
{:else}
	<p role="alert" data-files-notice={notice.state} class="rounded-md border border-amber-500/35 bg-amber-500/5 p-2 text-xs wrap-anywhere">
		{#if notice.state === "changed"}
			The files changed since the last preview: {nameFiles(notice.changed)}. This is the new preview. Check it before you review.
			{#if notice.kept.length}Your edits are kept, without the change on disk: {notice.kept.join(", ")}.{/if}
		{:else}
			The files could not be read again, so nothing was reviewed. {notice.message} This preview shows the last files that could be read.
		{/if}
	</p>
{/if}
