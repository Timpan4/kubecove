<script lang="ts">
	import { Alert, AlertDescription, Button } from "@/components/ui/svelte";
	import {
		clearYamlDraftNotice,
		discardOpenDrafts,
		yamlDraftNotice,
	} from "./yamlDraftGuard.svelte";

	$effect(() => {
		if (!yamlDraftNotice.hasBlockingDraft) {
			clearYamlDraftNotice();
		}
	});
</script>

{#if yamlDraftNotice.current}
	<Alert class="shrink-0 rounded-none border-x-0 border-t-0">
		<AlertDescription class="flex flex-wrap items-center justify-between gap-3">
			<span>{yamlDraftNotice.current}</span>
			<div class="flex items-center gap-2">
				<Button type="button" size="sm" variant="outline" onclick={clearYamlDraftNotice}>
					Stay
				</Button>
				{#if yamlDraftNotice.canDiscard}
					<Button type="button" size="sm" variant="destructive" onclick={discardOpenDrafts}>
						Discard
					</Button>
				{/if}
			</div>
		</AlertDescription>
	</Alert>
{/if}
