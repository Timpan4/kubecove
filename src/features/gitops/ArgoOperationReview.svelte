<script lang="ts">
	import { Button } from "@/components/ui/svelte";
	import type { ArgoOperationPreflight, ArgoOperationRequest } from "@/lib/types";
	import { argoReplaceText, argoReviewFacts, REPLACE_WARNING } from "./argo-operation-review";

	let { review, request, recoveryError, onClose }: {
		review: ArgoOperationPreflight;
		request: ArgoOperationRequest;
		/** Why the result of this operation cannot be followed. */
		recoveryError: string | null;
		onClose: (confirmed: boolean) => void;
	} = $props();
	const stated = $derived(argoReviewFacts(review));
	const headingId = $props.id();
</script>

<section aria-label="Review Argo CD operation" class="rounded-lg border bg-surface-1 p-3 text-xs space-y-2">
	<h3>Review Argo CD operation</h3>
	<p>{review.action} {review.transport} {request.application.context} Application {request.application.namespace} {request.application.name}</p>
	{#if stated}
		<div role="group" aria-labelledby={headingId} class="space-y-1.5 rounded-md border bg-muted/20 p-3">
			<h4 id={headingId} class="font-medium">{stated.section}</h4>
			<dl class="space-y-1">
				{#each stated.facts as { label, value } (label)}
					<div class="grid grid-cols-[7rem_minmax(0,1fr)] gap-x-3"><dt class="break-words text-muted-foreground">{label}</dt><dd class="break-words">{value}</dd></div>
				{/each}
			</dl>
			<p class="text-muted-foreground">{stated.note}</p>
		</div>
	{:else}
		<p>Revision: {request.revision ?? "Application default"}. History: {request.historyId ?? "none"}. Prune: {String(request.prune)}. Dry run: {String(request.dryRun)}. Replace: {argoReplaceText(review, request)}.</p>
		{#if review.syncOptions}<p>Sync options: {review.syncOptions.join(", ") || "none"}.</p>{/if}
	{/if}
	{#if review.syncOptions?.includes("Replace=true")}<p class="break-words text-amber-600 dark:text-amber-300">{REPLACE_WARNING}</p>{/if}
	{#if recoveryError}<p class="break-words">Recovery evidence is unavailable, so KubeCove cannot confirm the result: {recoveryError}</p><p class="break-words">Nothing was submitted. Confirm to submit it without this evidence.</p>{/if}
	<Button size="sm" onclick={() => onClose(true)}>Confirm Argo CD operation</Button>
	<Button size="sm" variant="outline" onclick={() => onClose(false)}>Cancel review</Button>
</section>
