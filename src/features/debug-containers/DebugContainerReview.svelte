<script lang="ts">
	import { TriangleAlert } from "lucide-svelte";
	import OperationScopeCard from "@/components/OperationScopeCard.svelte";
	import { Button, DialogDescription, DialogHeader, DialogTitle, Spinner } from "@/components/ui/svelte";
	import type { DebugReview } from "./debug-container-session";
	import { reviewSections, reviewTitle } from "./debug-containers-model";

	let { review, onSubmit, onCancel, onChangeOptions, onReviewAgain }: {
		review: DebugReview;
		onSubmit: () => void;
		onChangeOptions: () => void;
		onCancel: () => void;
		onReviewAgain: () => void;
	} = $props();

	const { preview } = $derived(review);
	const { target } = $derived(review.request);
	const submitting = $derived(review.status === "submitting");
	const admission = $derived(review.error?.includes("Admission refused the debug container"));
	const replaced = $derived(review.error?.includes("The Pod was replaced."));
</script>

<DialogHeader>
	<DialogTitle class="wrap-anywhere">{reviewTitle(target)}</DialogTitle>
	<DialogDescription class="wrap-anywhere">{preview?.effect ?? (review.status === "failed" ? "This debug container could not be reviewed." : "Checking this debug container with the API server.")}</DialogDescription>
</DialogHeader>
<OperationScopeCard context={target.clusterContext} namespace={target.namespace} kind="Pod" resource={target.podName} operationScope="One Pod" transport="Kubernetes API" />
{#if review.status === "checking"}
	<div class="flex items-center gap-2 text-xs text-muted-foreground"><Spinner />Checking with the API server</div>
{/if}
{#each preview ? reviewSections(preview) : [] as section (section.title)}
	<div role="group" aria-label={section.title} class={["min-w-0 rounded-md border p-3 text-xs", section.caution ? "border-amber-500/35 bg-amber-500/5" : "bg-background/70"]}>
		<h3 class="mb-1.5 font-semibold text-muted-foreground">{section.title}</h3>
		{#if section.lines.some(({ label }) => label)}
			<dl>
				{#each section.lines as line, index (index)}
					<div class="grid grid-cols-[minmax(7rem,2fr)_minmax(0,3fr)] gap-2 border-b py-1.5 last:border-b-0">
						<dt class="wrap-anywhere text-muted-foreground">{line.label}</dt>
						<dd class="wrap-anywhere font-semibold">{line.value}</dd>
					</div>
				{/each}
			</dl>
		{:else}
			<ul class="flex flex-col gap-1">
				{#each section.lines as line, index (index)}<li class="wrap-anywhere">{line.value}</li>{/each}
			</ul>
		{/if}
	</div>
{/each}
<!-- It stays in view: the lasting change has to be read before the button, and a refusal after it. -->
<div class="sticky -bottom-6 -mx-6 -mb-6 flex flex-col gap-3 border-t bg-surface-2 px-6 py-4">
	{#if preview}
		<p class="flex items-start gap-2 rounded-md border border-amber-500/35 bg-amber-500/5 p-3 text-xs">
			<TriangleAlert class="mt-0.5 size-3.5 shrink-0" />
			<span>{preview.persistence}</span>
		</p>
	{/if}
	{#if review.error}
		<p role="alert" class="wrap-anywhere rounded-md border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive">{review.error}</p>
		{#if admission}<p class="text-xs">Check the admission policy with your cluster administrator before trying again.</p>{/if}
	{/if}
	<div class="flex flex-wrap items-center justify-end gap-2">
		<Button variant="outline" disabled={submitting} onclick={onCancel}>Cancel</Button>
		{#if admission}
			<Button onclick={onChangeOptions}>Change options</Button>
		{:else if review.status === "failed" && !replaced}
			<Button onclick={onReviewAgain}>Review again</Button>
		{:else if preview}
			<Button disabled={submitting} onclick={onSubmit}>{submitting ? "Adding" : "Add debug container"}</Button>
		{/if}
	</div>
</div>
