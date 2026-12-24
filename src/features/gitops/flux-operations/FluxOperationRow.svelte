<script lang="ts">
	import { LockKeyhole } from "lucide-svelte";
	import { Button } from "@/components/ui/svelte";
	import type { FluxOperationAvailability, FluxOperationKind } from "@/lib/flux-operations-types";
	import { blockedReason, operationText } from "./flux-operations-model";

	let {
		row,
		source,
		disabled,
		onReview,
	}: {
		row: FluxOperationAvailability;
		/** The object is fetched, not applied. */
		source: boolean;
		disabled: boolean;
		onReview: (operation: FluxOperationKind) => void;
	} = $props();

	const text = $derived(operationText(row.operation));
	const blocked = $derived(blockedReason(row));
</script>

<div role="group" aria-label={text.label} class="flex items-start justify-between gap-3 py-3 pl-1">
	<div class="min-w-0 flex-1">
		<div class="font-medium">{text.label}</div>
		{#if blocked}
			<p class="mt-1 flex items-start gap-1 text-xs text-muted-foreground"><LockKeyhole class="mt-0.5 size-3.5 shrink-0" aria-hidden="true" /><span class="min-w-0 wrap-anywhere">{blocked}</span></p>
		{:else}
			<p class="mt-1 break-words text-xs text-muted-foreground">{text.description(source)}</p>
		{/if}
	</div>
	<Button type="button" variant="outline" size="sm" class="shrink-0" aria-label={`Review ${text.label}`} disabled={disabled || !row.available} onclick={() => onReview(row.operation)}>Review</Button>
</div>
