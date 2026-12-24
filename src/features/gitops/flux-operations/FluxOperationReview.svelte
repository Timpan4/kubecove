<script lang="ts">
	import { ExternalLink } from "lucide-svelte";
	import OperationScopeCard from "@/components/OperationScopeCard.svelte";
	import { Button, Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle, Spinner } from "@/components/ui/svelte";
	import type { DeliveryObjectRef } from "@/lib/delivery-types";
	import type { FluxOperationPermission } from "@/lib/flux-operations-types";
	import type { FluxReview } from "./flux-operation-session";
	import { isSourceKind, objectTitle, operationText, reviewSections, reviewTitle } from "./flux-operations-model";

	let {
		review,
		permission,
		available,
		formatTime,
		onSubmit,
		onClose,
		onReviewAgain,
		onOpenObject,
	}: {
		review: FluxReview;
		permission: FluxOperationPermission | undefined;
		/** Whether the object still allows this operation, so that a new review can succeed. */
		available: boolean;
		formatTime: (timestamp: string) => string;
		onSubmit: () => void;
		onClose: () => void;
		onReviewAgain: () => void;
		onOpenObject: (object: DeliveryObjectRef) => void;
	} = $props();

	let content = $state<HTMLElement>();
	const { target, preview, operation } = $derived(review);
	const submitting = $derived(review.status === "submitting");
	const sections = $derived(preview ? reviewSections(preview, permission) : []);
	const sourceObjects = $derived((preview?.sources ?? []).flatMap(({ object }) => object ? [object] : []));
	/** A reconcile applies what was fetched, so an old artifact has to be refreshed at its source. */
	const usesOldArtifact = $derived(!isSourceKind(target.kind) && operation !== "suspend" && sourceObjects.length > 0);
	const fetchedAt = $derived(preview?.revisions.find(({ role }) => role === "available")?.evidence.recordedAt);
</script>

<Dialog open onOpenChange={(open: boolean) => { if (!open) onClose(); }}>
	<!-- A dismissal while the request is sent would hide its refusal. -->
	<DialogContent
		class="max-h-[min(85vh,52rem)] flex max-w-2xl flex-col gap-0 overflow-hidden p-0"
		escapeKeydownBehavior={submitting ? "ignore" : "close"}
		interactOutsideBehavior={submitting ? "ignore" : "close"}
		onOpenAutoFocus={(event: Event) => { event.preventDefault(); content?.focus(); }}
	>
		<!-- It takes the focus, so a long review opens at its start and scrolls with the arrow keys. -->
		<!-- svelte-ignore a11y_no_noninteractive_tabindex -->
		<div bind:this={content} tabindex="0" class="grid min-h-0 gap-4 overflow-y-auto p-6 outline-none focus-visible:ring-1 focus-visible:ring-ring focus-visible:ring-inset">
			<DialogHeader>
				<DialogTitle class="wrap-anywhere">{reviewTitle(operation, target)}</DialogTitle>
				<DialogDescription>{preview?.effect ?? (review.status === "failed" ? "This operation could not be reviewed." : "Checking this object with the API server.")}</DialogDescription>
			</DialogHeader>
			<OperationScopeCard context={target.clusterContext} namespace={target.namespace} kind={target.kind} resource={target.name} operationScope="Flux object" transport="Kubernetes API" />
			{#if review.status === "checking"}
				<div class="flex items-center gap-2 text-xs text-muted-foreground"><Spinner />Checking with the API server</div>
			{/if}
			{#each sections as section (section.title)}
				<div role="group" aria-label={section.title} class={["min-w-0 rounded-md border p-3 text-xs", section.caution ? "border-amber-500/35 bg-amber-500/5" : "bg-background/70"]}>
					<h3 class="mb-1.5 font-semibold text-muted-foreground">{section.title}</h3>
					{#if section.lines.some(({ label }) => !label)}
						<ul class="flex flex-col gap-1">
							{#each section.lines.filter(({ label }) => !label) as line, index (index)}<li class="wrap-anywhere">{line.value}</li>{/each}
						</ul>
					{/if}
					{#if section.lines.some(({ label }) => label)}
						<dl>
							{#each section.lines.filter(({ label }) => label) as line, index (index)}
								<div class="grid grid-cols-[minmax(7rem,2fr)_minmax(0,3fr)] gap-2 border-b py-1.5 last:border-b-0">
									<dt class="wrap-anywhere text-muted-foreground">{line.label}</dt>
									<dd class="wrap-anywhere font-semibold">{line.value}</dd>
								</div>
							{/each}
						</dl>
					{/if}
					{#if section.title === "Source"}
						{#if fetchedAt}<p class="mt-1.5 text-muted-foreground">Available since {formatTime(fetchedAt)}</p>{/if}
						{#if usesOldArtifact}<p class="mt-1.5">This does not fetch the source. If you expect a newer revision, reconcile the source first.</p>{/if}
						<div class="mt-2 flex flex-wrap gap-2">
							{#each sourceObjects as object (objectTitle(object))}
								<Button type="button" variant="outline" size="sm" disabled={submitting} onclick={() => onOpenObject(object)}><ExternalLink data-icon="inline-start" />Open {objectTitle(object)}</Button>
							{/each}
						</div>
					{/if}
				</div>
			{/each}
		</div>
		<!-- Outside the scrolled part, because a submit from the end of a long review can come back with a message. -->
		<div class="flex flex-col gap-3 border-t px-6 py-4">
			{#if review.error}
				<p role="alert" class="max-h-40 overflow-y-auto wrap-anywhere rounded-md border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive">{review.error}</p>
			{/if}
			{#if review.snapshotError}
				<p role="status" class="max-h-40 overflow-y-auto wrap-anywhere rounded-md border border-amber-500/35 bg-amber-500/5 p-3 text-xs">Nothing was written yet. The state before this operation could not be read, so its result cannot be followed. {review.snapshotError}</p>
			{/if}
			<div class="flex flex-wrap items-center justify-end gap-2">
				<Button type="button" variant="outline" disabled={submitting} onclick={onClose}>Cancel</Button>
				{#if review.status === "failed" && available}
					<Button type="button" onclick={onReviewAgain}>Review again</Button>
				{:else if preview && review.status !== "failed"}
					<Button type="button" disabled={submitting} onclick={onSubmit}>{submitting ? "Submitting" : operationText(operation).label}</Button>
				{/if}
			</div>
		</div>
	</DialogContent>
</Dialog>
